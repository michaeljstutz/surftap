import { TimeoutError, type Channel } from '../channel';
import type { ExtensionMessage, HubMessage } from '../protocol';

/** An in-memory channel; the test plays the hub through `onSend`. */
export class FakeChannel implements Channel {
  readonly sent: ExtensionMessage[] = [];
  closed = false;
  onSend: (message: ExtensionMessage) => void = () => {};
  private readonly queue: HubMessage[] = [];
  private readonly waiters: Array<{
    resolve: (message: HubMessage) => void;
    reject: (error: Error) => void;
  }> = [];

  send(message: ExtensionMessage): void {
    if (this.closed) {
      throw new Error('send on a closed channel');
    }
    this.sent.push(message);
    queueMicrotask(() => this.onSend(message));
  }

  /** Delivers a hub message. */
  push(message: HubMessage): void {
    const waiter = this.waiters.shift();
    if (waiter) {
      waiter.resolve(message);
    } else {
      this.queue.push(message);
    }
  }

  next(timeoutMs: number): Promise<HubMessage> {
    const queued = this.queue.shift();
    if (queued) {
      return Promise.resolve(queued);
    }
    if (this.closed) {
      return Promise.reject(new Error('connection closed'));
    }
    return new Promise((resolve, reject) => {
      const waiter = {
        resolve: (message: HubMessage) => {
          clearTimeout(timer);
          resolve(message);
        },
        reject: (error: Error) => {
          clearTimeout(timer);
          reject(error);
        },
      };
      const timer = setTimeout(() => {
        this.waiters.splice(this.waiters.indexOf(waiter), 1);
        reject(new TimeoutError());
      }, timeoutMs);
      this.waiters.push(waiter);
    });
  }

  close(): void {
    this.closed = true;
    for (const waiter of this.waiters.splice(0)) {
      waiter.reject(new Error('connection closed'));
    }
  }
}
