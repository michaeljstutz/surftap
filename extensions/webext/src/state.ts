// What the background worker and popup share. Only the background writes.
import { browser } from 'wxt/browser';
import type { ConnectionStatus } from './connection';
import type { PairRequest, PinnedHub } from './pair';

export type PairingProgress =
  | { state: 'connecting' }
  | { state: 'confirm'; code: string }
  | { state: 'failed'; error: string };

/** Messages the popup sends to the background worker. */
export type PopupMessage =
  | { type: 'pair'; request: PairRequest }
  | { type: 'cancel-pairing' }
  | { type: 'forget' }
  | { type: 'retry' };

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

/** Session-only: connection status and pairing progress. */
export async function getSession(): Promise<{
  connection?: ConnectionStatus;
  pairing?: PairingProgress;
}> {
  return browser.storage.session.get(['connection', 'pairing']) as Promise<{
    connection?: ConnectionStatus;
    pairing?: PairingProgress;
  }>;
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
