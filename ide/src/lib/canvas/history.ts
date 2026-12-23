export interface HistoryOptions<T> {
  keyOf: (snapshot: T) => string;
  limit?: number;
  mergeWindowMs?: number;
  now?: () => number;
}

export interface CheckpointOptions {
  coalesceKey?: string | null;
}

/**
 * Snapshot-based undo/redo history.
 *
 * The caller owns the live state; `checkpoint` is called with the next
 * committed snapshot after a mutation. Consecutive checkpoints with the same
 * coalesceKey inside the merge window replace the previous step instead of
 * adding a new one, which gives text fields natural undo granularity.
 */
export class SnapshotHistory<T> {
  private past: T[] = [];
  private future: T[] = [];
  private present: T;
  private savedKey: string | null;
  private keyOf: (snapshot: T) => string;
  private limit: number;
  private mergeWindowMs: number;
  private now: () => number;
  private lastCoalesceKey: string | null = null;
  private lastCheckpointAt = 0;

  constructor(initial: T, options: HistoryOptions<T>) {
    this.keyOf = options.keyOf;
    this.limit = options.limit ?? 100;
    this.mergeWindowMs = options.mergeWindowMs ?? 1200;
    this.now = options.now ?? (() => Date.now());
    this.present = initial;
    this.savedKey = this.keyOf(initial);
  }

  reset(initial: T, options: { saved?: boolean } = {}): void {
    this.past = [];
    this.future = [];
    this.present = initial;
    this.lastCoalesceKey = null;
    this.lastCheckpointAt = 0;
    if (options.saved) this.savedKey = this.keyOf(initial);
  }

  markSaved(): void {
    this.savedKey = this.keyOf(this.present);
  }

  get current(): T {
    return this.present;
  }

  get canUndo(): boolean {
    return this.past.length > 0;
  }

  get canRedo(): boolean {
    return this.future.length > 0;
  }

  get isDirty(): boolean {
    return this.savedKey !== this.keyOf(this.present);
  }

  checkpoint(next: T, options: CheckpointOptions = {}): boolean {
    const nextKey = this.keyOf(next);
    if (nextKey === this.keyOf(this.present)) return false;
    const coalesceKey = options.coalesceKey?.trim() || null;
    const now = this.now();
    const merge =
      coalesceKey !== null &&
      coalesceKey === this.lastCoalesceKey &&
      now - this.lastCheckpointAt <= this.mergeWindowMs &&
      this.past.length > 0;
    if (!merge) {
      this.past.push(this.present);
      if (this.past.length > this.limit) this.past.shift();
    }
    this.present = next;
    this.future = [];
    this.lastCoalesceKey = coalesceKey;
    this.lastCheckpointAt = now;
    return true;
  }

  undo(): T | null {
    if (!this.canUndo) return null;
    const previous = this.past.pop()!;
    this.future.push(this.present);
    this.present = previous;
    this.lastCoalesceKey = null;
    this.lastCheckpointAt = 0;
    return this.present;
  }

  redo(): T | null {
    if (!this.canRedo) return null;
    const next = this.future.pop()!;
    this.past.push(this.present);
    this.present = next;
    this.lastCoalesceKey = null;
    this.lastCheckpointAt = 0;
    return this.present;
  }
}
