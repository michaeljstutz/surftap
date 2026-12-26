import { validate, type ErrorCode, type ExtensionMessage, type HubMessage } from './protocol';

/** A WebSocket to the hub that speaks validated protocol messages. */
export interface Channel {
  send(message: ExtensionMessage): void;
  /** The next hub message. Rejects on timeout, close, or an invalid message. */
  next(timeoutMs: number): Promise<HubMessage>;
  close(): void;
}

/** Opens a channel; aborting `signal` gives up on a socket still connecting. */
export type Connect = (url: string, signal?: AbortSignal) => Promise<Channel>;

/** How long a WebSocket may take to open. */
export const CONNECT_TIMEOUT_MS = 15_000;

/** The hub replied with a protocol `error`. */
export class HubError extends Error {
  constructor(
    readonly code: ErrorCode,
    message: string,
  ) {
    super(message);
    this.name = 'HubError';
  }
}

/** No hub message arrived in time; the channel stays usable. */
export class TimeoutError extends Error {
  constructor() {
    super('timed out waiting for the hub');
    this.name = 'TimeoutError';
  }
}

/** Narrows `message` to `type`, turning a hub `error` into a `HubError`. */
export function expectMessage<T extends HubMessage['type']>(
  message: HubMessage,
  type: T,
): Extract<HubMessage, { type: T }> {
  if (message.type === 'error') {
    throw new HubError(message.code, message.message);
  }
  if (message.type !== type) {
    throw new Error(`expected ${type}, got ${message.type}`);
  }
  return message as Extract<HubMessage, { type: T }>;
}

/** Opens a channel over the platform `WebSocket`. */
export const connectWebSocket: Connect = (url, signal) =>
  new Promise((resolve, reject) => {
    signal?.throwIfAborted();
    const socket = new WebSocket(url);
    const channel = new SocketChannel(socket);
    const settle = (error?: Error) => {
      clearTimeout(timer);
      signal?.removeEventListener('abort', abort);
      if (error) {
        socket.close();
        reject(error);
      } else {
        resolve(channel);
      }
    };
    const abort = () => settle(signal?.reason as Error);
    const timer = setTimeout(
      () => settle(new Error(`timed out connecting to ${url}`)),
      CONNECT_TIMEOUT_MS,
    );
    signal?.addEventListener('abort', abort, { once: true });
    socket.addEventListener('open', () => settle(), { once: true });
    socket.addEventListener('error', () => settle(new Error(`cannot connect to ${url}`)), {
      once: true,
    });
  });

type Waiter = {
  resolve: (message: HubMessage) => void;
  reject: (error: Error) => void;
};

class SocketChannel implements Channel {
  private readonly queue: HubMessage[] = [];
  private readonly waiters: Waiter[] = [];
  private failure: Error | undefined;

  constructor(private readonly socket: WebSocket) {
    socket.addEventListener('message', (event) => this.receive(event.data));
    socket.addEventListener('close', () => this.fail(new Error('connection closed')));
  }

  send(message: ExtensionMessage): void {
    this.socket.send(JSON.stringify(message));
  }

  next(timeoutMs: number): Promise<HubMessage> {
    const queued = this.queue.shift();
    if (queued) {
      return Promise.resolve(queued);
    }
    if (this.failure) {
      return Promise.reject(this.failure);
    }
    return new Promise((resolve, reject) => {
      const waiter: Waiter = {
        resolve: (message) => {
          clearTimeout(timer);
          resolve(message);
        },
        reject: (error) => {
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
    this.socket.close();
    this.fail(new Error('connection closed'));
  }

  private receive(data: unknown): void {
    let message: unknown;
    try {
      message = typeof data === 'string' ? JSON.parse(data) : undefined;
    } catch {
      message = undefined;
    }
    if (!validate.HubMessage(message)) {
      this.socket.close();
      this.fail(new Error('hub sent an invalid message'));
      return;
    }
    const waiter = this.waiters.shift();
    if (waiter) {
      waiter.resolve(message);
    } else {
      this.queue.push(message);
    }
  }

  private fail(error: Error): void {
    this.failure ??= error;
    for (const waiter of this.waiters.splice(0)) {
      waiter.reject(this.failure);
    }
  }
}
