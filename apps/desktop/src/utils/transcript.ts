import type {
  Entry,
  LiveAttemptDto,
  LiveSnapshotDto,
  QueueSnapshot,
  View,
} from "../types/bob";

export const PAGE_SIZE = 80;
export const OLDER_PAGE_SIZE = 100;
export const NEWER_PAGE_SIZE = 80;

export function hasEarlierHistory(entries: Entry[], pageSize: number): boolean {
  return entries.length >= pageSize && (entries[0]?.sequence ?? 0) > 1;
}

export function mergeDisplacedEntries(
  older: Entry[],
  prevEntries: Entry[] | undefined,
  nextEntries: Entry[]
): Entry[] {
  if (!prevEntries || prevEntries.length === 0 || nextEntries.length === 0) return older;
  const nextFirstSeq = nextEntries[0].sequence;
  const displaced = prevEntries.filter((e) => e.sequence < nextFirstSeq);
  if (displaced.length === 0) return older;
  const seen = new Set(older.map((e) => e.sequence));
  const extra = displaced.filter((e) => !seen.has(e.sequence));
  if (extra.length === 0) return older;
  return [...older, ...extra];
}

export function combineTranscriptEntries(
  view: View | null,
  olderEntries: Entry[],
  newerEntries: Entry[]
): Entry[] {
  if (!view) return [];
  if (olderEntries.length === 0 && newerEntries.length === 0) return view.entries;
  // A tail refresh may overlap both paging buffers. Prefer fresh tool states.
  const bySequence = new Map<number, Entry>();
  for (const page of [olderEntries, newerEntries, view.entries]) {
    for (const entry of page) bySequence.set(entry.sequence, entry);
  }
  return [...bySequence.values()].sort((a, b) => a.sequence - b.sequence);
}

export function acceptsRefresh(
  generation: number,
  currentGeneration: number,
  sequence: number,
  lastSequence: number
): boolean {
  return generation === currentGeneration && sequence >= lastSequence;
}

export function acceptsSnapshot(previous: LiveSnapshotDto | null, next: LiveSnapshotDto): boolean {
  return !previous || previous.session_id !== next.session_id ||
    (previous.instance === next.instance
      ? next.revision > previous.revision
      : next.sequence >= previous.sequence);
}

export function collectCommittedOperations(combinedEntries: Entry[]): Set<string> {
  const ops = new Set<string>();
  for (const e of combinedEntries) {
    if ((e.kind === "assistant" || e.kind === "recovery") && e.operation) {
      ops.add(e.operation);
    }
  }
  return ops;
}

export function selectLiveAttempt(
  live: LiveSnapshotDto | null,
  openedSessionId: string | null,
  selectedThreadId: string,
  viewSequence: number,
  committedOperations: Set<string>,
  threadState?: string
): LiveAttemptDto | null {
  if (!live || !selectedThreadId) return null;
  if (openedSessionId !== null && live.session_id !== openedSessionId) return null;
  const stale = viewSequence > live.sequence && threadState !== undefined &&
    threadState !== "active" && threadState !== "stopping";
  for (let i = live.attempts.length - 1; i >= 0; i--) {
    const a = live.attempts[i];
    if (
      !stale &&
      a.thread === selectedThreadId &&
      a.settled_sequence === null &&
      !committedOperations.has(a.operation)
    ) {
      return a;
    }
  }
  for (let i = live.attempts.length - 1; i >= 0; i--) {
    const a = live.attempts[i];
    if (
      a.thread === selectedThreadId &&
      a.settled_sequence !== null &&
      viewSequence < a.settled_sequence &&
      !committedOperations.has(a.operation)
    ) {
      return a;
    }
  }
  return null;
}

export interface QueuedMessageItem {
  id: string;
  text: string;
  attachments: number;
}

export function deriveQueuedMessages(
  combinedEntries: Entry[],
  metaQueue: QueueSnapshot | undefined,
  selectedThreadId: string
): QueuedMessageItem[] {
  const latestById = new Map<
    string,
    { state: string; sequence: number; text: string; attachments: number }
  >();
  for (const e of combinedEntries) {
    if (!e.submission || e.thread !== selectedThreadId) continue;
    const prev = latestById.get(e.submission.id);
    if (!prev || e.submission.sequence >= prev.sequence) {
      latestById.set(e.submission.id, {
        state: e.submission.state,
        sequence: e.submission.sequence,
        text: e.text,
        attachments: e.attachments?.length ?? 0,
      });
    }
  }
  const ordered: QueuedMessageItem[] = [];
  const seen = new Set<string>();
  if (metaQueue) {
    for (const item of metaQueue.pending) {
      if (item.thread !== selectedThreadId) continue;
      const known = latestById.get(item.id);
      if (known && known.sequence >= metaQueue.sequence && known.state !== "pending") {
        continue;
      }
      seen.add(item.id);
      ordered.push({
        id: item.id,
        text: item.text,
        attachments: known?.attachments ?? 0,
      });
    }
  }
  for (const e of combinedEntries) {
    if (!e.submission || e.thread !== selectedThreadId) continue;
    const id = e.submission.id;
    if (seen.has(id)) continue;
    const known = latestById.get(id);
    if (!known || known.state !== "pending") continue;
    if (metaQueue && metaQueue.sequence > known.sequence) {
      const metaSub = metaQueue.submissions.find((s) => s.id === id);
      if (metaSub && metaSub.state !== "pending") continue;
    }
    seen.add(id);
    ordered.push({
      id,
      text: known.text,
      attachments: known.attachments,
    });
  }
  return ordered;
}
