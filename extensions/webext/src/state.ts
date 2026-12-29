// What the background worker and popup share. Only the background writes.
import { browser } from 'wxt/browser';
import type { PauseOption } from './access';
import type { ConnectionStatus } from './connection';
import type { LimitedCapability } from './limits';
import type {
  Capability,
  CapabilitySetting,
  PolicyConfig,
  RootOverride,
  UnlockDuration,
} from './protocol';
import type { PairRequest, PinnedHub } from './pair';
import type { Decision, PromptInfo } from './prompts';

export type PairingProgress =
  | { state: 'connecting' }
  | { state: 'confirm'; code: string }
  | { state: 'failed'; error: string };

/** Messages the popup sends to the background worker. */
export type PopupMessage =
  | { type: 'pair'; request: PairRequest }
  | { type: 'cancel-pairing' }
  | { type: 'forget' }
  | { type: 'retry' }
  | { type: 'unlock'; duration: UnlockDuration }
  | { type: 'lock' }
  | { type: 'pause'; option: PauseOption }
  | { type: 'resume' }
  | { type: 'set-capability'; capability: Capability; setting: CapabilitySetting }
  | { type: 'limit-capability'; capability: LimitedCapability; limited: boolean }
  | { type: 'limit-folder'; capability: LimitedCapability; id: string; on: boolean }
  | { type: 'protect-folder'; id: string; protected: boolean }
  | { type: 'set-root-override'; id: string; override: Omit<RootOverride, 'id'> | null }
  | { type: 'reset-root-overrides' }
  | { type: 'import-settings'; policy: PolicyConfig; basis: string }
  | { type: 'decide'; requestId: string; decision: Decision };

/** A tool call running now, for the popup. */
export interface RunningCall {
  callId: number;
  tool: string;
  caller: string;
}

/** A label and a sentence for the connection to the hub. */
export function describeConnection(status: ConnectionStatus | undefined): [string, string] {
  switch (status?.state) {
    case 'connected':
      return ['Online', 'Connected to the hub.'];
    case 'offline':
      return [
        'Offline',
        `${status.reason}. Retrying at ${new Date(status.retryAt).toLocaleTimeString()}.`,
      ];
    case 'repair_needed':
      return ['Needs pairing', `${status.reason}. Forget this hub and pair again.`];
    default:
      return ['Connecting', 'Connecting to the hub…'];
  }
}

/** Survives restarts: the trusted hub. */
export async function getHub(): Promise<PinnedHub | undefined> {
  const { hub } = await browser.storage.local.get('hub');
  return hub as PinnedHub | undefined;
}

/** Saving or clearing the hub also clears a recorded `repair_needed`. */
export async function setHub(hub: PinnedHub | undefined): Promise<void> {
  await (hub
    ? browser.storage.local.remove('repairNeeded').then(() => browser.storage.local.set({ hub }))
    : browser.storage.local.remove(['hub', 'repairNeeded']));
}

/** Why the hub stopped trusting this browser, kept across worker restarts. */
export async function getRepairNeeded(): Promise<string | undefined> {
  const { repairNeeded } = await browser.storage.local.get('repairNeeded');
  return repairNeeded as string | undefined;
}

export async function setRepairNeeded(reason: string): Promise<void> {
  await browser.storage.local.set({ repairNeeded: reason });
}

export interface Session {
  connection?: ConnectionStatus;
  pairing?: PairingProgress;
  running?: RunningCall[];
  /** Requests waiting for the user's approval. */
  prompts?: PromptInfo[];
}

/** Session-only: connection, pairing, running calls, and prompts. */
export async function getSession(): Promise<Session> {
  return browser.storage.session.get([
    'connection',
    'pairing',
    'running',
    'prompts',
  ]) as Promise<Session>;
}

export async function setPrompts(prompts: PromptInfo[]): Promise<void> {
  await browser.storage.session.set({ prompts });
}

export async function setRunning(running: RunningCall[]): Promise<void> {
  await browser.storage.session.set({ running });
}

export async function setConnection(status: ConnectionStatus | undefined): Promise<void> {
  await (status
    ? browser.storage.session.set({ connection: status })
    : browser.storage.session.remove('connection'));
}

export async function setPairing(progress: PairingProgress | undefined): Promise<void> {
  await (progress
    ? browser.storage.session.set({ pairing: progress })
    : browser.storage.session.remove('pairing'));
}

/**
 * Names the hub checks for `machine`, `profile`, and `alias`: 1 to 64
 * characters, no `/`, no control characters, no surrounding spaces.
 */
export function validName(name: string): boolean {
  return (
    name.length > 0 &&
    Array.from(name).length <= 64 &&
    name.trim() === name &&
    !/[/\p{Cc}]/u.test(name)
  );
}

/** Plain `ws://` to another machine sends traffic unencrypted. */
export function insecureHubUrl(pairingString: string): boolean {
  try {
    const url = new URL(pairingString.trim().split('#')[0] ?? '');
    const host = url.hostname.replace(/^\[|\]$/g, '');
    const loopback = host === 'localhost' || host === '::1' || /^127(\.\d{1,3}){3}$/.test(host);
    return url.protocol === 'ws:' && !loopback;
  } catch {
    return false;
  }
}
