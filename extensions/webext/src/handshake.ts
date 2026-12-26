// Must match `hub/crates/surftap-protocol/src/{handshake,identity}.rs`; the
// shared vectors in `protocol/fixtures/handshake-vectors.json` check both.

export const HUB_SIG_LABEL = 'surftap-hub-v1';
export const EXT_SIG_LABEL = 'surftap-ext-v1';

/** Bytes backed by a plain `ArrayBuffer`, as WebCrypto requires. */
export type Bytes = Uint8Array<ArrayBuffer>;

const utf8 = new TextEncoder();

/** Bytes the hub signs in `hello_ack`. */
export function hubTranscript(extNonce: Bytes, hubNonce: Bytes, instanceId: string): Bytes {
  return transcript([utf8.encode(HUB_SIG_LABEL), extNonce, hubNonce, utf8.encode(instanceId)]);
}

/** Bytes the extension signs in `auth`. */
export function extTranscript(extNonce: Bytes, hubNonce: Bytes, hubId: string): Bytes {
  return transcript([utf8.encode(EXT_SIG_LABEL), extNonce, hubNonce, utf8.encode(hubId)]);
}

/** Each field is prefixed with its length as a big-endian u32. */
export function transcript(fields: Bytes[]): Bytes {
  const out = new Uint8Array(fields.reduce((n, f) => n + 4 + f.length, 0));
  const view = new DataView(out.buffer);
  let offset = 0;
  for (const field of fields) {
    view.setUint32(offset, field.length);
    out.set(field, offset + 4);
    offset += 4 + field.length;
  }
  return out;
}

/** `tgt_` plus the key fingerprint. */
export async function instanceId(publicKey: Bytes): Promise<string> {
  return `tgt_${await fingerprint(publicKey)}`;
}

/** `hub_` plus the key fingerprint. */
export async function hubId(publicKey: Bytes): Promise<string> {
  return `hub_${await fingerprint(publicKey)}`;
}

/** Lowercase base32 of the first 10 bytes of SHA-256: 16 characters. */
async function fingerprint(publicKey: Bytes): Promise<string> {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', publicKey));
  return base32(digest.subarray(0, 10));
}

const BASE32_ALPHABET = 'abcdefghijklmnopqrstuvwxyz234567';

/** RFC 4648 base32, lowercase, no padding. */
function base32(bytes: Bytes): string {
  let out = '';
  let buffer = 0;
  let bits = 0;
  for (const byte of bytes) {
    buffer = ((buffer << 8) | byte) & 0xfff;
    bits += 8;
    while (bits >= 5) {
      bits -= 5;
      out += BASE32_ALPHABET[(buffer >> bits) & 31];
    }
  }
  if (bits > 0) {
    out += BASE32_ALPHABET[(buffer << (5 - bits)) & 31];
  }
  return out;
}

export function base64UrlEncode(bytes: Bytes): string {
  return btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, '-')
    .replace(/\//g, '_')
    .replace(/=+$/, '');
}

/** Strict: rejects padding, `+`/`/`, whitespace, and nonzero trailing bits, as Rust does. */
export function base64UrlDecode(text: string): Bytes {
  if (!/^[A-Za-z0-9_-]*$/.test(text) || text.length % 4 === 1) {
    throw new TypeError('invalid base64url');
  }
  const bytes = Uint8Array.from(atob(text.replace(/-/g, '+').replace(/_/g, '/')), (c) =>
    c.charCodeAt(0),
  );
  if (base64UrlEncode(bytes) !== text) {
    throw new TypeError('invalid base64url');
  }
  return bytes;
}
