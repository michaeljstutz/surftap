import { readFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vite-plus/test';
import { base64UrlDecode, base64UrlEncode, hubId, instanceId, type Bytes } from './handshake';
import {
  codeInput,
  confirmationCode,
  extMac,
  extMacInput,
  hubMacInput,
  pairCommit,
  parsePairingString,
  verifyHubMac,
  type PairingTranscript,
} from './pairing';
import { PROTOCOL_VERSION, validate } from './protocol';

interface Party {
  publicKey: string;
}

type ParseCase = { input: string } & ({ wsUrl: string; secret: string } | { error: true });

interface Vectors {
  protocolVersion: number;
  secret: string;
  secretEncodings: { secret: string; text: string }[];
  wsUrl: string;
  pairingString: string;
  parseCases: ParseCase[];
  hub: Party & { hubId: string };
  extension: Party & { instanceId: string };
  extNonce: string;
  extCommit: string;
  hubNonce: string;
  machine: string;
  browser: string;
  profile: string;
  alias: string;
  hubMacInput: string;
  hubMac: string;
  extMacInput: string;
  extMac: string;
  codeInput: string;
  confirmationCode: string;
  withoutAlias: { hubMac: string; extMac: string; confirmationCode: string };
  leadingZeroCode: { alias: string; confirmationCode: string };
}

const vectors = JSON.parse(
  readFileSync(
    resolve(
      dirname(fileURLToPath(import.meta.url)),
      '../../../protocol/fixtures/pairing-vectors.json',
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

const secret = hex(vectors.secret);
const extNonce = base64UrlDecode(vectors.extNonce);

const transcript: PairingTranscript = {
  hubId: vectors.hub.hubId,
  hubPublicKey: base64UrlDecode(vectors.hub.publicKey),
  instanceId: vectors.extension.instanceId,
  extPublicKey: base64UrlDecode(vectors.extension.publicKey),
  extCommit: base64UrlDecode(vectors.extCommit),
  hubNonce: base64UrlDecode(vectors.hubNonce),
  machine: vectors.machine,
  browser: vectors.browser,
  profile: vectors.profile,
  alias: vectors.alias,
};

describe('pairing vectors', () => {
  it('protocol version matches the hub', () => {
    expect(PROTOCOL_VERSION).toBe(vectors.protocolVersion);
  });

  it('parses pairing strings like the hub writes them', () => {
    for (const { secret: bytes, text } of vectors.secretEncodings) {
      expect(toHex(parsePairingString(`ws://localhost/ws#${text}`).secret)).toBe(bytes);
    }
    for (const c of vectors.parseCases) {
      if ('error' in c) {
        expect(() => parsePairingString(c.input), JSON.stringify(c.input)).toThrow(TypeError);
      } else {
        const parsed = parsePairingString(c.input);
        expect(parsed.wsUrl).toBe(c.wsUrl);
        expect(toHex(parsed.secret)).toBe(c.secret);
      }
    }
  });

  it('derives the same IDs as the hub', async () => {
    expect(await hubId(transcript.hubPublicKey)).toBe(vectors.hub.hubId);
    expect(await instanceId(transcript.extPublicKey)).toBe(vectors.extension.instanceId);
  });

  it('builds the commitment, MAC inputs, MACs, and code like the hub', async () => {
    expect(base64UrlEncode(await pairCommit(extNonce))).toBe(vectors.extCommit);
    expect(toHex(hubMacInput(transcript))).toBe(vectors.hubMacInput);
    expect(toHex(extMacInput(transcript, extNonce))).toBe(vectors.extMacInput);
    expect(toHex(codeInput(transcript, extNonce))).toBe(vectors.codeInput);
    expect(await verifyHubMac(transcript, secret, base64UrlDecode(vectors.hubMac))).toBe(true);
    expect(base64UrlEncode(await extMac(transcript, secret, extNonce))).toBe(vectors.extMac);
    expect(await confirmationCode(transcript, extNonce)).toBe(vectors.confirmationCode);
  });

  it('treats an absent alias like the hub', async () => {
    const t = { ...transcript, alias: undefined };
    const w = vectors.withoutAlias;
    expect(await verifyHubMac(t, secret, base64UrlDecode(w.hubMac))).toBe(true);
    expect(base64UrlEncode(await extMac(t, secret, extNonce))).toBe(w.extMac);
    expect(await confirmationCode(t, extNonce)).toBe(w.confirmationCode);
  });

  it('keeps leading zeros in the confirmation code', async () => {
    const z = vectors.leadingZeroCode;
    expect(await confirmationCode({ ...transcript, alias: z.alias }, extNonce)).toBe(
      z.confirmationCode,
    );
  });

  it('rejects a hub MAC made with another secret or transcript', async () => {
    const hubMac = base64UrlDecode(vectors.hubMac);
    const wrongSecret = secret.slice();
    wrongSecret[0] = secret[0]! ^ 1;
    expect(await verifyHubMac(transcript, wrongSecret, hubMac)).toBe(false);
    expect(await verifyHubMac({ ...transcript, machine: 'other' }, secret, hubMac)).toBe(false);
  });

  it('validates pairing messages from the hub', () => {
    expect(
      validate.HubMessage({
        type: 'pair_hello_ack',
        protocolVersion: 1,
        hubId: vectors.hub.hubId,
        hubPublicKey: vectors.hub.publicKey,
        hubNonce: vectors.hubNonce,
        hubMac: vectors.hubMac,
      }),
    ).toBe(true);
    expect(validate.HubMessage({ type: 'pair_complete', targetKey: 'mac-mini/brave/main' })).toBe(
      true,
    );
    expect(validate.HubMessage({ type: 'pair_complete', targetKey: 'k', extra: 1 })).toBe(false);
    expect(
      validate.HubMessage({ type: 'error', code: 'pairing_rejected', message: 'declined' }),
    ).toBe(true);
  });
});
