// Must match `hub/crates/surftap-protocol/src/pairing.rs`; the shared vectors
// in `protocol/fixtures/pairing-vectors.json` check both.
import { transcript, type Bytes } from './handshake';

export const PAIR_COMMIT_LABEL = 'surftap-pair-commit-v1';
export const PAIR_HUB_MAC_LABEL = 'surftap-pair-hub-v1';
export const PAIR_EXT_MAC_LABEL = 'surftap-pair-ext-v1';
export const PAIR_CODE_LABEL = 'surftap-pair-code-v1';

/** Crockford base32: no I, L, O, or U. */
const SECRET_ALPHABET = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';

const utf8 = new TextEncoder();

export interface PairingString {
  /** Where to open the pairing WebSocket. */
  wsUrl: string;
  /** The 80-bit one-time secret. */
  secret: Bytes;
}

/**
 * Parses `wss://hub.example.ts.net/ws#7K2M-QX9D-4HRT-W8NP`. Surrounding
 * whitespace is ignored; the secret is case-insensitive and dashes are optional.
 */
export function parsePairingString(text: string): PairingString {
  const trimmed = text.trim();
  const hash = trimmed.indexOf('#');
  if (hash < 0) {
    throw new TypeError('pairing string has no secret');
  }
  const wsUrl = trimmed.slice(0, hash);
  let protocol: string;
  try {
    protocol = new URL(wsUrl).protocol;
  } catch {
    throw new TypeError('pairing string is not a URL');
  }
  if (protocol !== 'ws:' && protocol !== 'wss:') {
    throw new TypeError('pairing string must be a ws:// or wss:// URL');
  }
  return { wsUrl, secret: decodePairingSecret(trimmed.slice(hash + 1)) };
}

function decodePairingSecret(text: string): Bytes {
  const stripped = text.replace(/-/g, '');
  // Checked before uppercasing, which can turn non-ASCII into ASCII letters.
  if (!/^[0-9A-HJKMNP-TV-Za-hjkmnp-tv-z]{16}$/.test(stripped)) {
    throw new TypeError('pairing secret must be 16 Crockford base32 characters');
  }
  const chars = stripped.toUpperCase();
  let value = 0n;
  for (const c of chars) {
    value = (value << 5n) | BigInt(SECRET_ALPHABET.indexOf(c));
  }
  const secret = new Uint8Array(10);
  for (let i = 9; i >= 0; i--) {
    secret[i] = Number(value & 0xffn);
    value >>= 8n;
  }
  return secret;
}

/** Commitment to the extension nonce, sent in `pair_hello`. */
export async function pairCommit(extNonce: Bytes): Promise<Bytes> {
  return sha256(transcript([utf8.encode(PAIR_COMMIT_LABEL), extNonce]));
}

/** Everything both sides MAC and hash; an absent alias is an empty field. */
export interface PairingTranscript {
  hubId: string;
  hubPublicKey: Bytes;
  instanceId: string;
  extPublicKey: Bytes;
  extCommit: Bytes;
  hubNonce: Bytes;
  machine: string;
  browser: string;
  profile: string;
  alias?: string;
}

/** Bytes behind the hub's MAC in `pair_hello_ack`. */
export function hubMacInput(t: PairingTranscript): Bytes {
  return fields(t, PAIR_HUB_MAC_LABEL);
}

/** Bytes behind the extension's MAC in `pair_confirm`. */
export function extMacInput(t: PairingTranscript, extNonce: Bytes): Bytes {
  return fields(t, PAIR_EXT_MAC_LABEL, extNonce);
}

/** Bytes hashed into the confirmation code. */
export function codeInput(t: PairingTranscript, extNonce: Bytes): Bytes {
  return fields(t, PAIR_CODE_LABEL, extNonce);
}

/** Checks the hub's MAC before the extension reveals anything. */
export async function verifyHubMac(
  t: PairingTranscript,
  secret: Bytes,
  hubMac: Bytes,
): Promise<boolean> {
  return crypto.subtle.verify('HMAC', await hmacKey(secret, 'verify'), hubMac, hubMacInput(t));
}

export async function extMac(t: PairingTranscript, secret: Bytes, extNonce: Bytes): Promise<Bytes> {
  return new Uint8Array(
    await crypto.subtle.sign('HMAC', await hmacKey(secret, 'sign'), extMacInput(t, extNonce)),
  );
}

/** Six decimal digits both sides show for the user to compare. */
export async function confirmationCode(t: PairingTranscript, extNonce: Bytes): Promise<string> {
  const digest = await sha256(codeInput(t, extNonce));
  const value = new DataView(digest.buffer).getUint32(0);
  return String(value % 1_000_000).padStart(6, '0');
}

function fields(t: PairingTranscript, label: string, extNonce?: Bytes): Bytes {
  const parts = [
    utf8.encode(label),
    utf8.encode(t.hubId),
    t.hubPublicKey,
    utf8.encode(t.instanceId),
    t.extPublicKey,
    t.extCommit,
    t.hubNonce,
    utf8.encode(t.machine),
    utf8.encode(t.browser),
    utf8.encode(t.profile),
    utf8.encode(t.alias ?? ''),
  ];
  if (extNonce) {
    parts.push(extNonce);
  }
  return transcript(parts);
}

function hmacKey(secret: Bytes, usage: 'sign' | 'verify'): Promise<CryptoKey> {
  return crypto.subtle.importKey('raw', secret, { name: 'HMAC', hash: 'SHA-256' }, false, [usage]);
}

async function sha256(data: Bytes): Promise<Bytes> {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', data));
}
