import { expectMessage, TimeoutError, type Channel, type Connect } from './channel';
import { base64UrlDecode, base64UrlEncode, hubId, instanceId, type Bytes } from './handshake';
import {
  confirmationCode,
  extMac,
  pairCommit,
  parsePairingString,
  verifyHubMac,
  type PairingTranscript,
} from './pairing';
import { PROTOCOL_VERSION, type ExtensionMeta } from './protocol';

/** Per-step limit for hub replies; the hub's own step timeout is 10 s. */
export const STEP_TIMEOUT_MS = 15_000;
/** Chrome stops an MV3 service worker after 30 s without socket traffic. */
export const PING_INTERVAL_MS = 20_000;
/** Longer than the hub's 120 s approval window, so the hub decides first. */
export const APPROVAL_TIMEOUT_MS = 150_000;

/** The hub this browser trusts, saved after pairing. */
export interface PinnedHub {
  hubId: string;
  /** Base64url Ed25519 public key. */
  hubPublicKey: string;
  wsUrl: string;
  instanceId: string;
  targetKey: string;
}

export interface PairRequest {
  pairingString: string;
  machine: string;
  profile: string;
  alias?: string;
}

export interface PairOptions {
  connect: Connect;
  keyPair: CryptoKeyPair;
  meta: ExtensionMeta;
  /** Called with the code to compare once the hub has proven the secret. */
  onCode: (code: string) => void;
  signal?: AbortSignal;
  pingIntervalMs?: number;
}

/**
 * Runs the pairing protocol: the hub proves knowledge of the secret first,
 * then this side reveals its nonce, shows the confirmation code, and waits
 * for the operator's decision at the hub.
 */
export async function pair(request: PairRequest, options: PairOptions): Promise<PinnedHub> {
  const { wsUrl, secret } = parsePairingString(request.pairingString);
  const extPublicKey = new Uint8Array(
    await crypto.subtle.exportKey('raw', options.keyPair.publicKey),
  );
  const ownId = await instanceId(extPublicKey);
  const extNonce = crypto.getRandomValues(new Uint8Array(32));
  const extCommit = await pairCommit(extNonce);

  const channel = await options.connect(wsUrl, options.signal);
  const abort = () => channel.close();
  options.signal?.addEventListener('abort', abort);
  try {
    options.signal?.throwIfAborted();
    channel.send({
      type: 'pair_hello',
      protocolVersion: PROTOCOL_VERSION,
      extPublicKey: base64UrlEncode(extPublicKey),
      extCommit: base64UrlEncode(extCommit),
      machine: request.machine,
      profile: request.profile,
      ...(request.alias ? { alias: request.alias } : {}),
      meta: options.meta,
    });
    const ack = expectMessage(await channel.next(STEP_TIMEOUT_MS), 'pair_hello_ack');
    if (ack.protocolVersion !== PROTOCOL_VERSION) {
      throw new Error(`hub speaks protocol version ${ack.protocolVersion}`);
    }
    const hubPublicKey = decode32(ack.hubPublicKey);
    if (ack.hubId !== (await hubId(hubPublicKey))) {
      throw new Error('hub ID does not match its key');
    }
    const transcript: PairingTranscript = {
      hubId: ack.hubId,
      hubPublicKey,
      instanceId: ownId,
      extPublicKey,
      extCommit,
      hubNonce: decode32(ack.hubNonce),
      machine: request.machine,
      browser: options.meta.browser,
      profile: request.profile,
      ...(request.alias ? { alias: request.alias } : {}),
    };
    if (!(await verifyHubMac(transcript, secret, decode32(ack.hubMac)))) {
      throw new Error('the hub did not prove the pairing secret; check the pairing string');
    }
    channel.send({
      type: 'pair_confirm',
      extNonce: base64UrlEncode(extNonce),
      extMac: base64UrlEncode(await extMac(transcript, secret, extNonce)),
    });
    options.onCode(await confirmationCode(transcript, extNonce));

    const complete = await awaitDecision(channel, options.pingIntervalMs ?? PING_INTERVAL_MS);
    return {
      hubId: ack.hubId,
      hubPublicKey: ack.hubPublicKey,
      wsUrl,
      instanceId: ownId,
      targetKey: complete.targetKey,
    };
  } finally {
    options.signal?.removeEventListener('abort', abort);
    channel.close();
  }
}

/** Waits for `pair_complete`, pinging so the service worker stays alive. */
async function awaitDecision(channel: Channel, pingIntervalMs: number) {
  const deadline = Date.now() + APPROVAL_TIMEOUT_MS;
  for (;;) {
    const remaining = deadline - Date.now();
    if (remaining <= 0) {
      throw new Error('timed out waiting for approval at the hub');
    }
    let message;
    try {
      message = await channel.next(Math.min(pingIntervalMs, remaining));
    } catch (error) {
      if (error instanceof TimeoutError) {
        channel.send({ type: 'ping' });
        continue;
      }
      throw error;
    }
    if (message.type !== 'pong') {
      return expectMessage(message, 'pair_complete');
    }
  }
}

function decode32(text: string): Bytes {
  const bytes = base64UrlDecode(text);
  if (bytes.length !== 32) {
    throw new Error('hub sent a field of the wrong length');
  }
  return bytes;
}
