import { HubError, type Connect } from './channel';
import {
  Connection,
  type ConnectionOptions,
  type ConnectionStatus,
  type Dispatch,
} from './connection';
import { pair, type PairRequest, type PinnedHub } from './pair';
import type { ExtensionMeta } from './protocol';
import type { PairingProgress } from './state';

/** What the background worker talks to, injected so tests can fake it. */
export interface ControllerDeps {
  connect: Connect;
  dispatch: Dispatch;
  status?: ConnectionOptions['status'];
  /** A hub connection ended; calls waiting on it cannot be answered. */
  onClosed?: () => void;
  collectMeta: () => Promise<ExtensionMeta>;
  loadOrCreateKeyPair: () => Promise<CryptoKeyPair>;
  loadKeyPair: () => Promise<CryptoKeyPair | undefined>;
  deleteKeyPair: () => Promise<void>;
  getHub: () => Promise<PinnedHub | undefined>;
  setHub: (hub: PinnedHub | undefined) => Promise<void>;
  getRepairNeeded: () => Promise<string | undefined>;
  setRepairNeeded: (reason: string) => Promise<void>;
  getPairing: () => Promise<PairingProgress | undefined>;
  setPairing: (progress: PairingProgress | undefined) => Promise<void>;
  setConnection: (status: ConnectionStatus | undefined) => Promise<void>;
  /** Closes the unlock window, so a window never carries over to another hub. */
  lock: () => Promise<void>;
}

const REVOKED = 'the hub no longer trusts this browser';

/**
 * Owns pairing and the hub connection. Operations that read or change the
 * pinned hub and key run one at a time, so Forget hub cannot interleave
 * with a connection starting from the hub it is deleting.
 */
export class Controller {
  private connection: Connection | undefined;
  private pairing: AbortController | undefined;
  private queue: Promise<unknown> = Promise.resolve();

  constructor(private readonly deps: ControllerDeps) {}

  /** Worker start: drop a pairing the restart cut off, then connect. */
  async start(): Promise<void> {
    const pairing = await this.deps.getPairing();
    if (pairing && pairing.state !== 'failed') {
      await this.deps.setPairing(undefined);
    }
    await this.startConnection();
  }

  /** Reconnect now if a connection exists, otherwise try to start one. */
  ensure(): Promise<void> {
    if (this.connection) {
      this.connection.ensure();
      return Promise.resolve();
    }
    return this.startConnection();
  }

  startConnection(): Promise<void> {
    return this.exclusive(() => this.connectPinnedHub());
  }

  async pair(request: PairRequest): Promise<void> {
    const { deps } = this;
    this.pairing?.abort();
    const controller = new AbortController();
    this.pairing = controller;
    // A newer attempt replaced this one; it must not touch shared state.
    const superseded = () => this.pairing !== controller;
    await deps.setPairing({ state: 'connecting' });
    try {
      // Taken under the lock so a Forget in progress cannot delete it.
      let keyPair: CryptoKeyPair | undefined;
      await this.exclusive(async () => {
        controller.signal.throwIfAborted();
        keyPair = await deps.loadOrCreateKeyPair();
      });
      const hub = await pair(request, {
        connect: deps.connect,
        keyPair: keyPair!,
        meta: await deps.collectMeta(),
        onCode: (code) => {
          if (!superseded()) {
            void deps.setPairing({ state: 'confirm', code });
          }
        },
        signal: controller.signal,
      });
      await this.exclusive(async () => {
        // Forget hub or Cancel arrived after the hub approved.
        if (superseded() || controller.signal.aborted) {
          return;
        }
        await deps.lock();
        await deps.setHub(hub);
        await deps.setPairing(undefined);
        await this.connectPinnedHub();
      });
    } catch (error) {
      if (!superseded()) {
        await deps.setPairing(
          controller.signal.aborted ? undefined : { state: 'failed', error: describe(error) },
        );
      }
    } finally {
      if (this.pairing === controller) {
        this.pairing = undefined;
      }
    }
  }

  /** Reports the gate state to the hub, if connected. */
  sendStatus(): Promise<void> {
    return this.connection?.sendStatus() ?? Promise.resolve();
  }

  cancelPairing(): void {
    this.pairing?.abort();
  }

  forget(): Promise<void> {
    this.pairing?.abort();
    return this.exclusive(async () => {
      this.disconnect();
      await this.deps.lock();
      await this.deps.setHub(undefined);
      await this.deps.deleteKeyPair();
      await this.deps.setConnection(undefined);
      await this.deps.setPairing(undefined);
    });
  }

  private async connectPinnedHub(): Promise<void> {
    const { deps } = this;
    this.disconnect();
    const hub = await deps.getHub();
    if (!hub) {
      await deps.setConnection(undefined);
      return;
    }
    const repairNeeded = await deps.getRepairNeeded();
    const keyPair = repairNeeded === undefined ? await deps.loadKeyPair() : undefined;
    if (!keyPair) {
      const reason = repairNeeded ?? 'this browser lost its key';
      await deps.setConnection({ state: 'repair_needed', reason });
      return;
    }
    const connection = new Connection({
      connect: deps.connect,
      hub,
      keyPair,
      meta: deps.collectMeta,
      dispatch: deps.dispatch,
      status: deps.status,
      onClosed: deps.onClosed,
      onStatus: (status) => {
        if (this.connection !== connection) {
          return;
        }
        if (status.state === 'repair_needed') {
          status = { ...status, reason: status.reason || REVOKED };
          void deps.setRepairNeeded(status.reason);
        }
        void deps.setConnection(status);
      },
    });
    this.connection = connection;
    connection.ensure();
  }

  private disconnect(): void {
    this.connection?.stop();
    this.connection = undefined;
  }

  private exclusive(task: () => Promise<void>): Promise<void> {
    const run = this.queue.then(task);
    this.queue = run.catch(() => {});
    return run;
  }
}

function describe(error: unknown): string {
  if (error instanceof HubError) {
    switch (error.code) {
      case 'pairing_unavailable':
        return 'No pairing session is open at the hub, or it expired. Start a new one and paste the new pairing string.';
      case 'pairing_failed':
        return 'The pairing string did not match the hub. Check it and try again.';
      case 'pairing_rejected':
        return `The hub declined: ${error.message}.`;
      default:
        return `The hub refused: ${error.message}.`;
    }
  }
  return error instanceof Error ? error.message : String(error);
}
