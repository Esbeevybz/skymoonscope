/**
 * Client-Side Request Queue Manager for Contract Simulation Calls.
 *
 * Prevents hitting Soroban RPC rate limits by queuing incoming simulation requests
 * and pacing execution to a configurable rate (default: max 2 requests per second).
 */

export interface RequestQueueOptions {
  /** Maximum number of requests allowed per second. Defaults to 2. */
  maxRequestsPerSecond?: number;
  /** Fallback back-off (in seconds) when a 429 response has no valid Retry-After header. Defaults to 1. */
  defaultRetryAfterSeconds?: number;
}

/**
 * Extracts the Retry-After delay (in milliseconds) from a 429 response-like error.
 * Returns null when the error is not a rate-limit response or the header is missing/invalid.
 */
function parseRetryAfterMs(error: any, fallbackSeconds: number): number | null {
  if (!error) return null;

  const status =
    error.status ??
    error.statusCode ??
    error.response?.status ??
    error.response?.statusCode;

  if (status !== 429) return null;

  const rawHeader =
    error.retryAfter ??
    error.retry_after ??
    error.headers?.['retry-after'] ??
    error.headers?.['Retry-After'] ??
    error.response?.headers?.['retry-after'] ??
    error.response?.headers?.['Retry-After'] ??
    error.response?.headers?.get?.('retry-after');

  let seconds: number | null = null;

  if (typeof rawHeader === 'number' && Number.isFinite(rawHeader)) {
    seconds = rawHeader;
  } else if (typeof rawHeader === 'string' && rawHeader.trim() !== '') {
    const numeric = Number(rawHeader);
    if (Number.isFinite(numeric)) {
      seconds = numeric;
    } else {
      const parsedDate = Date.parse(rawHeader);
      if (!Number.isNaN(parsedDate)) {
        seconds = Math.max(0, (parsedDate - Date.now()) / 1000);
      }
    }
  }

  if (seconds === null || !Number.isFinite(seconds) || seconds < 0) {
    seconds = fallbackSeconds;
  }

  return Math.ceil(seconds * 1000);
}

interface QueuedTask<T> {
  task: () => Promise<T>;
  resolve: (value: T | PromiseLike<T>) => void;
  reject: (reason?: any) => void;
}

export class RequestQueueManager {
  private queue: QueuedTask<any>[] = [];
  private maxRequestsPerSecond: number;
  private minIntervalMs: number;
  private defaultRetryAfterSeconds: number;
  private lastExecutionTime: number = 0;
  private activeCount: number = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private backoffUntil: number = 0;

  constructor(options: RequestQueueOptions = {}) {
    this.maxRequestsPerSecond = options.maxRequestsPerSecond ?? 2;
    this.minIntervalMs = Math.ceil(1000 / this.maxRequestsPerSecond);
    this.defaultRetryAfterSeconds = options.defaultRetryAfterSeconds ?? 1;
  }

  /**
   * Enqueues an async task (e.g. RPC contract simulation call) to be executed within the rate limit.
   */
  public enqueue<T>(task: () => Promise<T>): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      this.queue.push({ task, resolve, reject });
      this.processQueue();
    });
  }

  /**
   * Returns the current number of tasks waiting in the queue.
   */
  public getQueueLength(): number {
    return this.queue.length;
  }

  /**
   * Returns true if there are tasks currently executing or waiting in the queue.
   */
  public isProcessing(): boolean {
    return this.activeCount > 0 || this.queue.length > 0;
  }

  /**
   * Clears all pending tasks in the queue and rejects them with an error.
   */
  public clear(): void {
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    const cancelled = [...this.queue];
    this.queue = [];
    for (const item of cancelled) {
      item.reject(new Error('Request queue cleared'));
    }
  }

  private processQueue(): void {
    if (this.queue.length === 0 || this.timer !== null) {
      return;
    }

    const now = Date.now();
    const timeSinceLast = now - this.lastExecutionTime;
    const rateLimitWait = Math.max(0, this.backoffUntil - now);
    const waitTime = Math.max(rateLimitWait, Math.max(0, this.minIntervalMs - timeSinceLast));

    if (waitTime > 0) {
      this.timer = setTimeout(() => {
        this.timer = null;
        this.executeNext();
      }, waitTime);
    } else {
      this.executeNext();
    }
  }

  private executeNext(): void {
    if (this.queue.length === 0) {
      return;
    }

    const nextItem = this.queue.shift();
    if (!nextItem) return;

    this.activeCount++;
    this.lastExecutionTime = Date.now();

    try {
      const promise = nextItem.task();
      Promise.resolve(promise)
        .then(nextItem.resolve)
        .catch((err) => {
          const retryAfterMs = parseRetryAfterMs(err, this.defaultRetryAfterSeconds);
          if (retryAfterMs !== null) {
            this.backoffUntil = Math.max(this.backoffUntil, Date.now() + retryAfterMs);
          }
          nextItem.reject(err);
        })
        .finally(() => {
          this.activeCount = Math.max(0, this.activeCount - 1);
          this.processQueue();
        });
    } catch (err) {
      const retryAfterMs = parseRetryAfterMs(err, this.defaultRetryAfterSeconds);
      if (retryAfterMs !== null) {
        this.backoffUntil = Math.max(this.backoffUntil, Date.now() + retryAfterMs);
      }
      nextItem.reject(err);
      this.activeCount = Math.max(0, this.activeCount - 1);
      this.processQueue();
    }
  }
}

/**
 * Singleton instance of Simulation Queue Manager configured for 2 requests per second limit.
 */
export const simulationQueueManager = new RequestQueueManager({ maxRequestsPerSecond: 2 });

/**
 * Higher-order function to wrap an async call with the rate-limiting simulation queue manager.
 */
export function wrapWithRateLimit<TArgs extends any[], TRet>(
  fn: (...args: TArgs) => Promise<TRet>,
  queueManager: RequestQueueManager = simulationQueueManager,
): (...args: TArgs) => Promise<TRet> {
  return (...args: TArgs) => queueManager.enqueue(() => fn(...args));
}
