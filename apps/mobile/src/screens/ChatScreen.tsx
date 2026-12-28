import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Activity,
  ArrowLeft,
  Boxes,
  Brain,
  ChevronDown,
  ChevronRight,
  Folder,
  PanelsTopLeft,
  SlidersHorizontal,
  CornerDownLeft,
  GitBranch,
  GitFork,
  ImagePlus,
  Loader2,
  Pencil,
  Play,
  RotateCcw,
  Send,
  Shield,
  Shrink,
  Square,
  Terminal,
  Trash2,
  Users,
  X,
  Zap,
} from "lucide-react";
import {
  AgentsSidebar,
  Markdown,
  PromptDeck,
  TodoShelf,
  TranscriptView,
} from "@bob/ui";
import type {
  Entry,
  ImageAttachmentInput,
  LiveAttemptDto,
  LiveSnapshotDto,
  MetadataSnapshot,
  ModelInfo,
  OpenedSessionDto,
  PermissionMode,
  ReasoningEffort,
  SessionSnapshot,
  SessionTrace,
  View,
} from "@bob/ui/types/bob";
import {
  compactModelLabel,
  extractTodosFromEntries,
  formatDuration,
  formatTokens,
  formatToolText,
  modelProvider,
  shortModelName,
  workspaceName,
} from "@bob/ui/utils/format";
import { remoteApi, type ConnectionStateEvent } from "../api/remote";
import { WorkspaceViews, type WorkspaceSelection } from "../components/WorkspaceViews";

const WORKBENCH = [
  { id: "agents", label: "Agents", icon: Users },
  { id: "files", label: "Files", icon: Folder },
  { id: "changes", label: "Changes", icon: GitBranch },
  { id: "jobs", label: "Jobs", icon: Activity },
  { id: "terminal", label: "Terminal", icon: Terminal },
] as const;
type PanelId = Exclude<(typeof WORKBENCH)[number]["id"], "terminal">;

interface ChatScreenProps {
  sessionId: string;
  initialOpened?: OpenedSessionDto | null;
  connection: ConnectionStateEvent;
  selectionRef: React.RefObject<WorkspaceSelection>;
  onOpenTerminal: (workspace: string) => void;
  onBack: () => void;
  onOpenForkedSession: (opened: OpenedSessionDto) => void;
  onReconnect: () => Promise<void>;
}

interface PendingImage extends ImageAttachmentInput {
  id: string;
  previewUrl: string;
}

const REASONING_LEVELS: ReasoningEffort[] = ["off", "low", "medium", "high", "max"];
const PAGE_LIMIT = 80;
const MAX_PENDING_IMAGES = 8;
const MAX_IMAGE_BYTES = 10 * 1024 * 1024;

function mergeEntries(existing: Entry[], incoming: Entry[]): Entry[] {
  if (incoming.length === 0) return existing;
  const bySeq = new Map<number, Entry>();
  for (const e of existing) bySeq.set(e.sequence, e);
  for (const e of incoming) bySeq.set(e.sequence, e);
  return Array.from(bySeq.values()).sort((a, b) => a.sequence - b.sequence);
}

export const ChatScreen: React.FC<ChatScreenProps> = ({
  sessionId,
  initialOpened,
  connection,
  selectionRef,
  onOpenTerminal,
  onBack,
  onOpenForkedSession,
  onReconnect,
}) => {
  const [mode, setMode] = useState<"live" | "read_only" | "connecting">(
    initialOpened?.mode ?? "connecting"
  );
  const [session, setSession] = useState<SessionSnapshot | null>(
    initialOpened?.session ?? null
  );
  const [view, setView] = useState<View | null>(initialOpened?.view ?? null);
  const [entries, setEntries] = useState<Entry[]>(
    initialOpened?.view.entries ?? []
  );
  const [metadata, setMetadata] = useState<MetadataSnapshot | null>(
    initialOpened?.metadata ?? null
  );
  const [models, setModels] = useState<ModelInfo[]>(initialOpened?.models ?? []);
  const [selectedThreadId, setSelectedThreadId] = useState<string>(
    initialOpened?.session.thread ?? ""
  );
  const [liveSnapshot, setLiveSnapshot] = useState<LiveSnapshotDto | null>(null);
  const [loading, setLoading] = useState(!initialOpened);
  const [loadingMore, setLoadingMore] = useState(false);
  const [hasMoreBefore, setHasMoreBefore] = useState(
    (initialOpened?.view.entries.length ?? 0) >= PAGE_LIMIT
  );
  const [error, setError] = useState<string | null>(null);

  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [pendingImages, setPendingImages] = useState<PendingImage[]>([]);
  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);

  const drawer = useRef<HTMLDialogElement>(null);
  const [settings, setSettings] = useState(false);
  const [panel, setPanel] = useState<{ id: PanelId; jobId?: string } | null>(null);
  const [steeringIds, setSteeringIds] = useState<Set<string>>(() => new Set());
  const [recallingIds, setRecallingIds] = useState<Set<string>>(() => new Set());
  const [diagSheet, setDiagSheet] = useState<{
    trace: SessionTrace | null;
    loading: boolean;
    error: string | null;
    expanded: Set<number>;
  } | null>(null);
  const [inspector, setInspector] = useState<{
    title: string;
    text?: string;
    markdown?: boolean;
    imageUrl?: string;
    meta?: string;
  } | null>(null);

  const selectedThreadRef = useRef(selectedThreadId);
  selectedThreadRef.current = selectedThreadId;
  const openedSessionRef = useRef<string | null>(
    initialOpened?.session.id ?? null
  );
  const lastSeqRef = useRef<number>(initialOpened?.view.sequence ?? 0);
  const refreshingRef = useRef(false);
  const refreshPendingRef = useRef(false);
  const refreshTimerRef = useRef<number | null>(null);
  const threadReqIdRef = useRef(0);
  const loadMoreReqIdRef = useRef(0);
  const diagReqIdRef = useRef(0);
  const diagOpenRef = useRef(false);

  const refreshView = useCallback(
    async (threadId?: string) => {
      const target = threadId || selectedThreadRef.current;
      if (!target) return;
      if (refreshingRef.current) {
        refreshPendingRef.current = true;
        return;
      }
      refreshingRef.current = true;
      let overrideTarget: string | undefined = threadId;
      try {
        do {
          refreshPendingRef.current = false;
          const activeTarget = overrideTarget || selectedThreadRef.current;
          overrideTarget = undefined;
          if (!activeTarget) break;
          const [v, meta] = await Promise.all([
            remoteApi.getView(activeTarget, null, PAGE_LIMIT, sessionId),
            remoteApi.getMetadata(activeTarget, sessionId).catch(() => null),
          ]);
          if (activeTarget !== selectedThreadRef.current) continue;
          lastSeqRef.current = Math.max(lastSeqRef.current, v.sequence);
          setView(v);
          setEntries((prev) => mergeEntries(prev, v.entries));
          if (meta) {
            setMetadata(meta);
            setSession(meta.session);
          }
        } while (refreshPendingRef.current);
      } catch (err) {
        setError(String(err));
      } finally {
        refreshingRef.current = false;
      }
    },
    [sessionId]
  );

  const scheduleRefresh = useCallback(() => {
    if (refreshTimerRef.current !== null) return;
    refreshTimerRef.current = window.setTimeout(() => {
      refreshTimerRef.current = null;
      void refreshView();
    }, 80);
  }, [refreshView]);

  useEffect(() => {
    return () => {
      if (refreshTimerRef.current !== null) {
        window.clearTimeout(refreshTimerRef.current);
        refreshTimerRef.current = null;
      }
      threadReqIdRef.current += 1;
      loadMoreReqIdRef.current += 1;
      diagReqIdRef.current += 1;
      diagOpenRef.current = false;
    };
  }, []);

  // Reset opened guard when P2P disconnects so reconnecting cleanly re-opens once
  useEffect(() => {
    if (connection.state === "disconnected") {
      openedSessionRef.current = null;
    }
  }, [connection.state]);

  // Release remote session lease on exit or session switch
  useEffect(() => {
    return () => {
      if (openedSessionRef.current === sessionId) {
        openedSessionRef.current = null;
        void remoteApi.closeSession(sessionId).catch(() => {});
      }
    };
  }, [sessionId]);

  // Open session once per sessionId / connection
  useEffect(() => {
    if (connection.state !== "connected") return;
    if (openedSessionRef.current === sessionId) return;
    let cancelled = false;
    openedSessionRef.current = sessionId;
    setLoading(true);
    setError(null);
    remoteApi
      .openSession(sessionId)
      .then((opened) => {
        if (cancelled) {
          if (opened) void remoteApi.closeSession(sessionId).catch(() => {});
          return;
        }
        if (!opened) {
          openedSessionRef.current = null;
          setError("Session could not be opened.");
          return;
        }
        lastSeqRef.current = opened.view.sequence;
        setMode(opened.mode);
        setSession(opened.session);
        setView(opened.view);
        setEntries(opened.view.entries);
        setMetadata(opened.metadata);
        setModels(opened.models);
        setSelectedThreadId(opened.session.thread);
        setHasMoreBefore(opened.view.entries.length >= PAGE_LIMIT);
      })
      .catch((err) => {
        if (!cancelled) {
          openedSessionRef.current = null;
          setError(String(err));
        }
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, connection.state]);

  // Subscribe once per sessionId to pushed live snapshots & readonly ticks
  useEffect(() => {
    let disposed = false;
    let unlistenLive: (() => void) | null = null;
    let unlistenTick: (() => void) | null = null;

    remoteApi
      .onLiveSnapshot((snap) => {
        if (disposed || snap.session_id !== sessionId) return;
        setLiveSnapshot(snap);
        if (snap.sequence > lastSeqRef.current) {
          scheduleRefresh();
        }
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlistenLive = fn;
        }
      });

    remoteApi
      .onReadonlyTick((tick) => {
        if (disposed || tick.session_id !== sessionId) return;
        if (tick.sequence > lastSeqRef.current) {
          scheduleRefresh();
        }
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlistenTick = fn;
        }
      });

    return () => {
      disposed = true;
      unlistenLive?.();
      unlistenTick?.();
    };
  }, [sessionId, scheduleRefresh]);

  // Auto-size mobile composer textarea
  useEffect(() => {
    const el = textareaRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, 120)}px`;
  }, [draft]);

  const handleSelectThread = useCallback(
    async (threadId: string) => {
      const reqId = ++threadReqIdRef.current;
      loadMoreReqIdRef.current += 1;
      selectedThreadRef.current = threadId;
      setSelectedThreadId(threadId);
      setPanel(null);
      setLoading(true);
      setLoadingMore(false);
      try {
        const [v, meta] = await Promise.all([
          remoteApi.getView(threadId, null, PAGE_LIMIT, sessionId),
          remoteApi.getMetadata(threadId, sessionId).catch(() => null),
        ]);
        if (threadReqIdRef.current !== reqId || selectedThreadRef.current !== threadId) {
          return;
        }
        setView(v);
        setEntries(v.entries);
        setHasMoreBefore(v.entries.length >= PAGE_LIMIT);
        if (meta) {
          setMetadata(meta);
          setSession(meta.session);
        }
      } catch (err) {
        if (threadReqIdRef.current === reqId) {
          setError(String(err));
        }
      } finally {
        if (threadReqIdRef.current === reqId) {
          setLoading(false);
        }
      }
    },
    [sessionId]
  );

  const handleLoadMore = useCallback(async () => {
    if (loadingMore || !hasMoreBefore || entries.length === 0 || !selectedThreadId) {
      return;
    }
    const targetThread = selectedThreadId;
    const reqId = ++loadMoreReqIdRef.current;
    const oldest = entries[0].sequence;
    setLoadingMore(true);
    try {
      const older = await remoteApi.getView(
        targetThread,
        oldest,
        PAGE_LIMIT,
        sessionId
      );
      if (
        loadMoreReqIdRef.current !== reqId ||
        selectedThreadRef.current !== targetThread
      ) {
        return;
      }
      if (older.entries.length < PAGE_LIMIT) {
        setHasMoreBefore(false);
      }
      setEntries((prev) => mergeEntries(older.entries, prev));
    } catch (err) {
      if (loadMoreReqIdRef.current === reqId) {
        setError(String(err));
      }
    } finally {
      if (loadMoreReqIdRef.current === reqId) {
        setLoadingMore(false);
      }
    }
  }, [entries, hasMoreBefore, loadingMore, selectedThreadId, sessionId]);

  const handleInspect = useCallback(
    (title: string, text: string, markdown?: boolean) => {
      setInspector({ title, text, markdown });
    },
    []
  );

  const handleInspectImage = useCallback(
    (title: string, imageUrl: string, meta?: string) => {
      setInspector({ title, imageUrl, meta });
    },
    []
  );

  const rootThreadId = session?.thread ?? selectedThreadId;
  const isRootThread = selectedThreadId === rootThreadId;
  const currentThread = useMemo(
    () => view?.threads.find((t) => t.id === selectedThreadId) ?? null,
    [view?.threads, selectedThreadId]
  );

  // Filter retired live attempts by settled_sequence (reverse scan picks newest active attempt)
  const latestEntrySeq =
    entries.length > 0 ? entries[entries.length - 1].sequence : 0;
  const activeAttempt: LiveAttemptDto | null = useMemo(() => {
    if (!liveSnapshot) return null;
    for (let i = liveSnapshot.attempts.length - 1; i >= 0; i--) {
      const a = liveSnapshot.attempts[i];
      if (a.thread !== selectedThreadId) continue;
      if (a.settled_sequence !== null && a.settled_sequence <= latestEntrySeq) {
        continue;
      }
      return a;
    }
    return null;
  }, [liveSnapshot, selectedThreadId, latestEntrySeq]);

  const isBusy =
    currentThread?.state === "active" ||
    currentThread?.state === "stopping" ||
    activeAttempt !== null;
  const isStopping =
    currentThread?.state === "stopping" || Boolean(activeAttempt?.stopping);

  const waitingAgents = useMemo(
    () =>
      (view?.threads ?? []).filter(
        (t) =>
          t.id !== rootThreadId &&
          (t.needs_approval || t.state === "held" || t.state === "interrupted")
      ),
    [view?.threads, rootThreadId]
  );
  const waitingAgentsCount = waitingAgents.length;
  const activeAgentsCount = useMemo(
    () =>
      (view?.threads ?? []).filter(
        (t) =>
          t.id !== rootThreadId &&
          (t.state === "active" || t.state === "stopping")
      ).length,
    [view?.threads, rootThreadId]
  );

  const queuedMessages = useMemo(() => {
    const latestById = new Map<
      string,
      { state: string; sequence: number; text: string }
    >();
    for (const e of entries) {
      if (!e.submission || e.thread !== selectedThreadId) continue;
      const prev = latestById.get(e.submission.id);
      if (!prev || e.submission.sequence >= prev.sequence) {
        latestById.set(e.submission.id, {
          state: e.submission.state,
          sequence: e.submission.sequence,
          text: e.text,
        });
      }
    }
    const queueSnap = metadata?.queue;
    const queueSeq = queueSnap?.sequence ?? -1;
    const subStateById = new Map<string, { state: string; sequence: number }>();
    for (const s of queueSnap?.submissions ?? []) {
      const prev = subStateById.get(s.id);
      if (!prev || s.sequence >= prev.sequence) {
        subStateById.set(s.id, { state: s.state, sequence: s.sequence });
      }
    }
    const pendingFromMeta = (queueSnap?.pending ?? []).filter(
      (p) => p.thread === selectedThreadId
    );
    const out: Array<{ id: string; text: string; steering: boolean }> = [];
    const seen = new Set<string>();
    for (const p of pendingFromMeta) {
      const entryInfo = latestById.get(p.id);
      if (entryInfo && entryInfo.sequence >= queueSeq && entryInfo.state !== "pending") {
        continue;
      }
      seen.add(p.id);
      out.push({ id: p.id, text: p.text, steering: steeringIds.has(p.id) });
    }
    for (const [id, info] of latestById.entries()) {
      if (info.state !== "pending" || seen.has(id)) continue;
      const snapSub = subStateById.get(id);
      if (snapSub && snapSub.sequence >= info.sequence && snapSub.state !== "pending") {
        continue;
      }
      seen.add(id);
      out.push({ id, text: info.text, steering: steeringIds.has(id) });
    }
    return out;
  }, [entries, metadata?.queue, selectedThreadId, steeringIds]);

  const fallbackTodos = useMemo(() => extractTodosFromEntries(entries), [entries]);
  const todos =
    metadata?.controls.todos && metadata.controls.todos.length > 0
      ? metadata.controls.todos
      : fallbackTodos;

  const runningShellJobs = useMemo(
    () =>
      (metadata?.jobs ?? []).filter(
        (j) =>
          j.session === sessionId && j.kind === "shell" &&
          j.background &&
          (j.state === "running" || j.state === "stopping")
      ),
    [metadata?.jobs, sessionId]
  );

  const threadDecisions = useMemo(
    () => (view?.decisions ?? []).filter((d) => d.thread === selectedThreadId),
    [selectedThreadId, view?.decisions]
  );

  const singleProvider = useMemo(() => {
    const providers = new Set(
      models.map((m) => modelProvider(m.id)).filter(Boolean)
    );
    return providers.size <= 1;
  }, [models]);

  const displayModelLabel = (id: string) =>
    compactModelLabel(id, !singleProvider);

  const handleSend = async (forceSteer = false) => {
    const text = draft.trim();
    if (!text && pendingImages.length === 0) return;
    if (!selectedThreadId || mode !== "live") return;
    setSending(true);
    setError(null);
    const steer = isBusy && forceSteer;
    const attachments: ImageAttachmentInput[] = pendingImages.map((img) => ({
      media_type: img.media_type,
      filename: img.filename,
      data_base64: img.data_base64,
    }));
    try {
      await remoteApi.submitMessage(
        selectedThreadId,
        text,
        steer,
        sessionId,
        attachments.length > 0 ? attachments : undefined
      );
      setDraft("");
      setPendingImages([]);
      await refreshView();
    } catch (err) {
      setError(String(err));
    } finally {
      setSending(false);
    }
  };

  const handleSteerQueued = async (submissionId: string) => {
    if (!selectedThreadId || mode !== "live") return;
    setSteeringIds((prev) => new Set(prev).add(submissionId));
    setError(null);
    try {
      await remoteApi.steerSubmission(selectedThreadId, submissionId, sessionId);
      await refreshView();
    } catch (err) {
      setError(String(err));
    } finally {
      setSteeringIds((prev) => {
        const next = new Set(prev);
        next.delete(submissionId);
        return next;
      });
    }
  };

  const handleRecallQueued = async (
    submissionId: string,
    text: string,
    restoreToDraft: boolean
  ) => {
    if (!selectedThreadId || mode !== "live") return;
    setRecallingIds((prev) => new Set(prev).add(submissionId));
    setError(null);
    try {
      await remoteApi.recallSubmission(selectedThreadId, submissionId, sessionId);
      if (restoreToDraft) {
        setDraft((prev) => (prev.trim() ? `${text}\n${prev}` : text));
        window.setTimeout(() => textareaRef.current?.focus(), 30);
      }
      await refreshView();
    } catch (err) {
      setError(String(err));
    } finally {
      setRecallingIds((prev) => {
        const next = new Set(prev);
        next.delete(submissionId);
        return next;
      });
    }
  };

  const closeDiagSheet = useCallback(() => {
    diagReqIdRef.current += 1;
    diagOpenRef.current = false;
    setDiagSheet(null);
  }, []);

  const handleOpenDiagnostics = async () => {
    const reqId = ++diagReqIdRef.current;
    diagOpenRef.current = true;
    closeForSessionAction();
    setDiagSheet({ trace: null, loading: true, error: null, expanded: new Set() });
    try {
      const trace = await remoteApi.getSessionTrace(sessionId, selectedThreadId || null);
      if (diagReqIdRef.current !== reqId || !diagOpenRef.current) return;
      setDiagSheet({ trace, loading: false, error: null, expanded: new Set() });
    } catch (err) {
      if (diagReqIdRef.current !== reqId || !diagOpenRef.current) return;
      setDiagSheet({ trace: null, loading: false, error: String(err), expanded: new Set() });
    }
  };

  const handleStop = async () => {
    if (!selectedThreadId) return;
    try {
      await remoteApi.stopThread(selectedThreadId, sessionId);
      await refreshView();
    } catch (err) {
      setError(String(err));
    }
  };

  const handlePickImages = (files: FileList | null) => {
    if (!files) return;
    let remaining = Math.max(0, MAX_PENDING_IMAGES - pendingImages.length);
    for (const file of Array.from(files)) {
      if (!file.type.startsWith("image/")) continue;
      if (remaining <= 0) {
        setError(`At most ${MAX_PENDING_IMAGES} images can be attached per message.`);
        break;
      }
      if (file.size > MAX_IMAGE_BYTES) {
        setError(`"${file.name}" exceeds the 10 MB image limit.`);
        continue;
      }
      remaining -= 1;
      const reader = new FileReader();
      reader.onload = () => {
        const result = String(reader.result || "");
        const comma = result.indexOf(",");
        if (comma < 0) return;
        const b64 = result.slice(comma + 1);
        setPendingImages((prev) => {
          if (prev.length >= MAX_PENDING_IMAGES) return prev;
          return [
            ...prev,
            {
              id: `${Date.now()}-${Math.random()}`,
              media_type: file.type,
              filename: file.name,
              data_base64: b64,
              previewUrl: result,
            },
          ];
        });
      };
      reader.readAsDataURL(file);
    }
  };

  const policyValue =
    session?.permissions.mode === "plan"
      ? "plan"
      : session?.policy.yolo
        ? "yolo"
        : (session?.permissions.mode ?? "normal");

  const handlePolicyChange = async (next: string) => {
    if (!session) return;
    try {
      if (next === "yolo") {
        if (session.permissions.mode === "plan") {
          await remoteApi.setPermissionMode("normal", sessionId);
        }
        if (!session.policy.yolo) {
          await remoteApi.setYolo(true, sessionId);
        }
      } else if (next === "plan") {
        await remoteApi.setPermissionMode("plan", sessionId);
      } else {
        if (session.policy.yolo) {
          await remoteApi.setYolo(false, sessionId);
        }
        if (session.permissions.mode !== next) {
          await remoteApi.setPermissionMode(next as PermissionMode, sessionId);
        }
      }
      await refreshView();
    } catch (err) {
      setError(String(err));
    }
  };

  const handleModelChange = async (nextModel: string) => {
    if (!selectedThreadId || !session) return;
    try {
      const updated = await remoteApi.setModel(
        selectedThreadId,
        nextModel,
        session.profile.reasoning,
        sessionId
      );
      setSession(updated);
    } catch (err) {
      setError(String(err));
    }
  };

  const handleReasoningChange = async (nextReasoning: string) => {
    if (!selectedThreadId || !session) return;
    try {
      const updated = await remoteApi.setModel(
        selectedThreadId,
        session.profile.model,
        nextReasoning,
        sessionId
      );
      setSession(updated);
    } catch (err) {
      setError(String(err));
    }
  };

  const canEdit = mode === "live" && connection.state === "connected";
  // The host discards empty sessions on close, making a retained terminal unreachable.
  const terminalHint = connection.state !== "connected" ? "Host disconnected"
    : mode === "read_only" ? "Read-only session"
    : !canEdit ? "Connecting…"
    : initialOpened && isRootThread && !entries.length ? "Send a message first"
    : null;
  const closeForSessionAction = () => {
    drawer.current?.close();
    setPanel(null);
  };
  const showDrawer = (composer: boolean) => {
    setSettings(composer);
    drawer.current?.showModal();
  };

  const headerTitle = isRootThread
    ? session?.title?.trim() ||
      (session ? workspaceName(session.workspace) : "Session")
    : currentThread?.name || "Subagent";

  return (
    <div className="mobile-root">
      <header className="mobile-topbar" inert={!!panel} aria-hidden={!!panel}>
        <button
          type="button"
          className="btn-ghost mobile-icon-btn"
          onClick={() => {
            if (!isRootThread && rootThreadId) {
              void handleSelectThread(rootThreadId);
            } else {
              onBack();
            }
          }}
          title={isRootThread ? "Back to sessions" : "Back to main thread"}
        >
          <ArrowLeft size={19} />
        </button>

        <span
          className={`conn-dot ${connection.state}`}
          title={`Connection: ${connection.state}`}
        />

        <div className="mobile-topbar-title">
          <span className="mobile-topbar-heading">{headerTitle}</span>
          <span className="mobile-topbar-sub">
            {session ? workspaceName(session.workspace) : ""}
            {mode === "read_only" ? " · read-only" : ""}
          </span>
        </div>

        <button type="button" className="btn-ghost mobile-icon-btn" disabled={!session}
          onClick={() => showDrawer(false)} aria-label="Workbench" aria-haspopup="dialog">
          <PanelsTopLeft size={19} />
          {waitingAgentsCount > 0 ? (
            <span className="mobile-badge">{waitingAgentsCount}</span>
          ) : activeAgentsCount > 0 ? (
            <span className="mobile-badge active">{activeAgentsCount}</span>
          ) : null}
        </button>
      </header>

      {connection.state !== "connected" && (
        <div className="mobile-banner warn" style={{ margin: "6px 10px 0" }}>
          <span style={{ flex: 1 }}>
            {connection.state === "connecting"
              ? "Reconnecting to host…"
              : "Disconnected from host."}
          </span>
          {connection.state === "disconnected" && (
            <button
              type="button"
              className="btn-secondary mobile-btn"
              onClick={() => {
                void onReconnect().catch((err) => setError(String(err)));
              }}
            >
              Reconnect
            </button>
          )}
        </div>
      )}

      {error && (
        <div className="mobile-banner error" style={{ margin: "6px 10px 0" }}>
          <span style={{ flex: 1 }}>{error}</span>
          <button
            type="button"
            className="btn-ghost mobile-icon-btn"
            aria-label="Dismiss error"
            onClick={() => setError(null)}
          >
            <X size={14} />
          </button>
        </div>
      )}

      <div className="mobile-chat-body" inert={!!panel} aria-hidden={!!panel}>
        <div className="mobile-chat-transcript">
          {loading && entries.length === 0 ? (
            <div className="mobile-empty">
              <Loader2 size={22} className="spin" />
              <span>Loading conversation…</span>
            </div>
          ) : (
            <TranscriptView
              sessionId={sessionId}
              entries={entries}
              isRootThread={isRootThread}
              threadId={selectedThreadId}
              threads={view?.threads}
              onSelectThread={handleSelectThread}
              liveAttempt={activeAttempt}
              isBusy={isBusy}
              isStopping={isStopping}
              hasMoreBefore={hasMoreBefore}
              loadingMore={loadingMore}
              onLoadMore={handleLoadMore}
              hidePendingSubmissions={true}
              showTimeline={false}
              overscanPx={800}
              onInspect={handleInspect}
              onInspectImage={handleInspectImage}
            />
          )}
        </div>

        {/* Waiting subagent attention strip */}
        {isRootThread && waitingAgents.length > 0 && (
          <div className="mobile-waiting-strip">
            <span className="mobile-waiting-copy">
              {waitingAgents.length === 1
                ? `${waitingAgents[0].name || "Agent"} needs attention`
                : `${waitingAgents.length} subagents need attention`}
            </span>
            <button
              type="button"
              className="btn-secondary mobile-btn"
              onClick={() =>
                waitingAgents.length === 1
                  ? handleSelectThread(waitingAgents[0].id)
                  : setPanel({ id: "agents" })
              }
            >
              Inspect
            </button>
          </div>
        )}

        {/* Approvals, questions, plan reviews */}
        <PromptDeck
          sessionId={sessionId}
          mode={mode}
          decisions={threadDecisions}
          controls={metadata?.controls ?? null}
          jobs={[]}
          onRefresh={() => {
            void refreshView();
          }}
          onError={(msg) => setError(msg)}
        />

        {/* Running background shells only (hidden when empty) */}
        {runningShellJobs.length > 0 && (
          <div className="mobile-jobs-bar">
            {runningShellJobs.map((job) => (
              <button
                key={job.id}
                type="button"
                className="mobile-job-pill"
                onClick={() => setPanel({ id: "jobs", jobId: job.id })}
              >
                <Terminal size={12} />
                <span>{formatToolText(job.title)}</span>
              </button>
            ))}
          </div>
        )}

        {/* Composer */}
        <div className="mobile-composer-wrap">
          <div className="composer-shell">
            {todos.length > 0 && <TodoShelf key={sessionId} sessionId={sessionId} todos={todos} embedded />}

            {queuedMessages.length > 0 && mode === "live" && (
              <div className={`queue-shelf ${todos.length > 0 ? "stacked" : "top"}`}>
                <div className="queue-shelf-head">
                  <span>Queued ({queuedMessages.length})</span>
                </div>
                <div className="queue-shelf-list">
                  {queuedMessages.map((item) => {
                    const busyItem = steeringIds.has(item.id) || recallingIds.has(item.id);
                    return (
                      <div key={item.id} className="queue-shelf-row">
                        <span className="queue-shelf-text">{item.text}</span>
                        <div className="queue-shelf-actions">
                          <button
                            type="button"
                            className="queue-steer-btn"
                            disabled={busyItem}
                            onClick={() => void handleSteerQueued(item.id)}
                          >
                            <Zap size={14} />
                            {item.steering ? "Steering…" : "Steer"}
                          </button>
                          <button
                            type="button"
                            className="queue-icon-btn"
                            disabled={busyItem}
                            title="Edit"
                            onClick={() => void handleRecallQueued(item.id, item.text, true)}
                          >
                            <Pencil size={15} />
                          </button>
                          <button
                            type="button"
                            className="queue-icon-btn"
                            disabled={busyItem}
                            title="Remove"
                            onClick={() => void handleRecallQueued(item.id, item.text, false)}
                          >
                            <X size={15} />
                          </button>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </div>
            )}

            {pendingImages.length > 0 && (
              <div className="pending-images-strip">
                {pendingImages.map((img) => (
                  <div key={img.id} className="pending-image-chip">
                    <img className="pending-image-thumb" src={img.previewUrl} alt={img.filename ?? "attachment"} />
                    <span className="pending-image-name">{img.filename}</span>
                    <button
                      type="button"
                      className="pending-image-remove"
                      aria-label={`Remove ${img.filename ?? "attachment"}`}
                      onClick={() =>
                        setPendingImages((prev) =>
                          prev.filter((item) => item.id !== img.id)
                        )
                      }
                    >
                      <X size={14} />
                    </button>
                  </div>
                ))}
              </div>
            )}

            <div className="composer-box">
              <textarea
                ref={textareaRef}
                rows={1}
                className="composer-textarea"
                aria-label="Message bob"
                placeholder={
                  mode === "read_only"
                    ? "Read-only session (active in CLI)"
                    : isBusy
                      ? "Queue a follow-up or steer…"
                      : "Message bob…"
                }
                disabled={mode !== "live" || connection.state !== "connected"}
                value={draft}
                onChange={(e) => setDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey && !e.metaKey && !e.ctrlKey) {
                    e.preventDefault();
                    void handleSend(false);
                  }
                }}
              />

              <div className="composer-footer">
                <div className="composer-controls">
                  <input
                    ref={fileInputRef}
                    type="file"
                    accept="image/*"
                    multiple
                    hidden
                    onChange={(e) => {
                      handlePickImages(e.target.files);
                      e.target.value = "";
                    }}
                  />
                  <button
                    type="button"
                    className="btn-ghost composer-icon-btn"
                    onClick={() => fileInputRef.current?.click()}
                    disabled={!canEdit}
                    aria-label="Attach image"
                    title="Attach image"
                  >
                    <ImagePlus size={13} />
                  </button>
                  <button type="button" className="btn-ghost mobile-settings"
                    onClick={() => showDrawer(true)} disabled={!session}
                    aria-label="Composer settings" aria-haspopup="dialog">
                    {policyValue === "normal" ? <SlidersHorizontal size={13} /> : (
                      <span className={`composer-chip ${policyValue === "auto_accept" ? "auto" : policyValue}`}>
                        {policyValue === "yolo" ? <Zap size={11} /> : <SlidersHorizontal size={11} />}
                        {policyValue === "auto_accept" ? "Auto" : policyValue === "plan" ? "Plan" : "YOLO"}
                      </span>
                    )}
                  </button>
                </div>
                <div className="composer-actions">
                  {isBusy && !draft.trim() && pendingImages.length === 0 ? (
                    <button
                      type="button"
                      className="btn-danger composer-act-btn"
                      onClick={handleStop}
                      disabled={isStopping}
                    >
                      {isStopping ? <Loader2 size={15} className="spin" /> : <Square size={12} />}
                      {isStopping ? "Stopping…" : "Stop"}
                    </button>
                  ) : (
                    <>
                      {isBusy && (
                        <button
                          type="button"
                          className="queue-steer-btn"
                          onClick={() => void handleSend(true)}
                          disabled={sending || mode !== "live" || connection.state !== "connected"}
                          title="Steer immediately"
                        >
                          <Zap size={15} />
                          Steer
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn-primary composer-send-btn"
                        onClick={() => void handleSend(false)}
                        disabled={
                          sending ||
                          mode !== "live" ||
                          connection.state !== "connected" ||
                          (!draft.trim() && pendingImages.length === 0)
                        }
                      >
                        {sending ? (
                          <Loader2 size={16} className="spin" />
                        ) : isBusy ? (
                          <CornerDownLeft size={16} />
                        ) : (
                          <Send size={16} />
                        )}
                        {isBusy ? "Queue" : "Send"}
                      </button>
                    </>
                  )}
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>

      <dialog ref={drawer} className="mobile-dialog" aria-label={settings ? "Composer settings" : "Workbench"}
        onClick={(event) => { if (event.target === event.currentTarget) drawer.current?.close(); }}>
        <div className="mobile-sheet">
          <div className="mobile-sheet-head">
            <span className="mobile-sheet-title">{settings ? "Composer settings" : "Workbench"}</span>
            <button className="btn-ghost mobile-icon-btn" aria-label="Close drawer" onClick={() => drawer.current?.close()}>
              <X size={19} />
            </button>
          </div>
          <div className="mobile-sheet-body mobile-drawer" key={settings ? "settings" : "workbench"}>
            {settings && session ? (
              <>
                <label className="mobile-setting">
                  <Shield size={19} /> Permissions
                  <span>{policyValue === "auto_accept" ? "Auto-Accept" : policyValue === "normal" ? "Ask" : policyValue === "plan" ? "Plan" : "YOLO"}</span>
                  <ChevronDown size={15} />
                  <select
                    value={policyValue}
                    disabled={!canEdit}
                    onChange={(e) => handlePolicyChange(e.target.value)}
                    aria-label="Permission policy"
                  >
                    <option value="normal">Ask</option>
                    <option value="auto_accept">Auto-Accept</option>
                    <option value="plan">Plan</option>
                    <option value="yolo">YOLO</option>
                  </select>
                </label>
                <label className="mobile-setting">
                  <Boxes size={19} /> Model
                  <span>{displayModelLabel(session.profile.model)}</span>
                  <ChevronDown size={15} />
                  <select
                    value={session.profile.model}
                    disabled={!canEdit}
                    onChange={(e) => handleModelChange(e.target.value)}
                    aria-label="Model"
                  >
                    {models.length > 0 ? (
                      models.map((m) => (
                        <option key={m.id} value={m.id}>
                          {displayModelLabel(m.id)}
                        </option>
                      ))
                    ) : (
                      <option value={session.profile.model}>
                        {displayModelLabel(session.profile.model)}
                      </option>
                    )}
                  </select>
                </label>
                <label className="mobile-setting">
                  <Brain size={19} /> Thinking
                  <span>{session.profile.reasoning}</span>
                  <ChevronDown size={15} />
                  <select
                    value={session.profile.reasoning}
                    disabled={!canEdit}
                    onChange={(e) => handleReasoningChange(e.target.value)}
                    aria-label="Thinking effort"
                  >
                    {REASONING_LEVELS.map((lvl) => (
                      <option key={lvl} value={lvl}>
                        {lvl}
                      </option>
                    ))}
                  </select>
                </label>
              </>
            ) : (
              <>
                {WORKBENCH.map(({ id, label, icon: Icon }) => (
                  <button key={id} className="btn-ghost mobile-menu-item" disabled={id === "terminal" && !!terminalHint}
                    onClick={() => {
                      drawer.current?.close();
                      if (id === "terminal") {
                        setPanel(null);
                        if (session) onOpenTerminal(session.workspace);
                      } else {
                        setPanel({ id });
                      }
                    }}>
                    <Icon size={19} /> {label}
                    {id === "terminal" && terminalHint ? (
                      <small>{terminalHint}</small>
                    ) : <ChevronRight size={16} />}
                  </button>
                ))}
                <div className="mobile-drawer-section">Session</div>
                <button
                  type="button"
                  className="btn-ghost mobile-menu-item"
                  onClick={() => void handleOpenDiagnostics()}
                >
                  <Activity size={17} />
                  Session diagnostics
                </button>
                {canEdit && (
                  <>
                    <button
                      type="button"
                      className="btn-ghost mobile-menu-item"
                      onClick={async () => {
                        closeForSessionAction();
                        try {
                          await remoteApi.resumeThread(selectedThreadId, sessionId);
                          await refreshView();
                        } catch (err) {
                          setError(String(err));
                        }
                      }}
                    >
                      <Play size={17} />
                      Resume thread
                    </button>
                    <button
                      type="button"
                      className="btn-ghost mobile-menu-item"
                      onClick={async () => {
                        closeForSessionAction();
                        try {
                          const forked = await remoteApi.forkSession(sessionId);
                          onOpenForkedSession(forked);
                        } catch (err) {
                          setError(String(err));
                        }
                      }}
                    >
                      <GitFork size={17} />
                      Fork session
                    </button>
                    <button
                      type="button"
                      className="btn-ghost mobile-menu-item"
                      onClick={async () => {
                        closeForSessionAction();
                        try {
                          await remoteApi.compactThread(selectedThreadId, sessionId);
                          await refreshView();
                        } catch (err) {
                          setError(String(err));
                        }
                      }}
                    >
                      <Shrink size={17} />
                      Compact context
                    </button>
                    <button
                      type="button"
                      className="btn-ghost mobile-menu-item"
                      onClick={async () => {
                        closeForSessionAction();
                        try {
                          await remoteApi.unwindThread(selectedThreadId, sessionId);
                          await refreshView();
                        } catch (err) {
                          setError(String(err));
                        }
                      }}
                    >
                      <RotateCcw size={17} />
                      Unwind last turn
                    </button>
                    <button
                      type="button"
                      className="btn-ghost mobile-menu-item"
                      style={{ color: "var(--red-text)" }}
                      onClick={async () => {
                        closeForSessionAction();
                        try {
                          await remoteApi.clearThread(selectedThreadId, sessionId);
                          setEntries([]);
                          setHasMoreBefore(false);
                          await refreshView();
                        } catch (err) {
                          setError(String(err));
                        }
                      }}
                    >
                      <Trash2 size={17} />
                      Clear thread
                    </button>
                  </>
                )}
              </>
            )}
          </div>
        </div>
      </dialog>

      {panel && session && (
        <section className="mobile-root mobile-workbench">
          <header className="mobile-topbar">
            <button className="btn-ghost mobile-icon-btn" aria-label="Back to chat" onClick={() => setPanel(null)}>
              <ArrowLeft size={19} />
            </button>
            <div className="mobile-topbar-title">
              <span className="mobile-topbar-heading">{WORKBENCH.find(item => item.id === panel.id)?.label}</span>
              <span className="mobile-topbar-sub">{session.workspace}</span>
            </div>
            <button className="btn-ghost mobile-icon-btn" aria-label="Workbench" onClick={() => showDrawer(false)}>
              <PanelsTopLeft size={19} />
            </button>
          </header>
          {panel.id === "agents" ? view && (
            <AgentsSidebar embedded
              threads={view.threads}
              threadDetails={metadata?.threads ?? []}
              rootThreadId={rootThreadId}
              selectedThreadId={selectedThreadId}
              mode={mode}
              onSelect={handleSelectThread}
              onStop={async (tid) => {
                try {
                  await remoteApi.stopThread(tid, sessionId);
                  await refreshView();
                } catch (err) {
                  setError(String(err));
                }
              }}
              onResume={async (tid) => {
                try {
                  await remoteApi.resumeThread(tid, sessionId);
                  await refreshView();
                } catch (err) {
                  setError(String(err));
                }
              }}
            />
          ) : (
            <WorkspaceViews view={panel.id} workspace={session.workspace} sessionId={sessionId}
              hostId={connection.machine?.endpoint_id} jobs={metadata?.jobs ?? []} initialJobId={panel.jobId}
              selectionRef={selectionRef} readOnly={!canEdit} onRefresh={scheduleRefresh} />
          )}
        </section>
      )}

      {/* Session diagnostics sheet */}
      {diagSheet && (
        <div
          className="mobile-sheet-backdrop"
          onClick={closeDiagSheet}
        >
          <div className="mobile-sheet" onClick={(e) => e.stopPropagation()}>
            <div className="mobile-sheet-head">
              <Activity size={16} color="var(--accent)" />
              <span className="mobile-sheet-title">Session Diagnostics</span>
              <button
                type="button"
                className="btn-ghost mobile-icon-btn"
                onClick={closeDiagSheet}
              >
                <X size={18} />
              </button>
            </div>
            <div className="mobile-sheet-body">
              {diagSheet.loading ? (
                <div className="mobile-empty">
                  <Loader2 size={20} className="spin" />
                </div>
              ) : diagSheet.error ? (
                <div className="mobile-banner error">{diagSheet.error}</div>
              ) : diagSheet.trace ? (
                (() => {
                  const t = diagSheet.trace;
                  const totalIn =
                    t.usage.input_tokens +
                    t.usage.cache_read_input_tokens +
                    t.usage.cache_creation_input_tokens;
                  const cachePct =
                    totalIn > 0
                      ? `${((t.usage.cache_read_input_tokens / totalIn) * 100).toFixed(1)}%`
                      : "—";
                  const splitTotal = Math.max(
                    1,
                    t.ttft_ms_total +
                      t.stream_ms_total +
                      t.tool_exec_ms_total +
                      t.wait_ms_total
                  );
                  return (
                    <div className="mobile-diag-stack">
                      <div className="diag-pills-row mono">
                        <span className="stat-pill green">{cachePct} cached</span>
                        <span className="stat-pill">
                          P50 TTFT{" "}
                          {t.p50_first_output_ms !== null
                            ? formatDuration(t.p50_first_output_ms)
                            : "—"}
                        </span>
                        <span className="stat-pill">
                          P95{" "}
                          {t.p95_request_ms !== null
                            ? formatDuration(t.p95_request_ms)
                            : "—"}
                        </span>
                        <span className="stat-pill">
                          {t.total_requests} req · {t.total_tool_calls} tools
                        </span>
                        {t.retries > 0 && (
                          <span className="stat-pill amber">{t.retries} retries</span>
                        )}
                      </div>

                      <div className="mobile-diag-card">
                        <div className="mobile-section-label">Where Time Went</div>
                        <div className="stat-split-bar" style={{ height: 10 }}>
                          {t.ttft_ms_total > 0 && (
                            <div
                              className="stat-split-seg"
                              style={{
                                width: `${(t.ttft_ms_total / splitTotal) * 100}%`,
                                background: "var(--amber)",
                              }}
                            />
                          )}
                          {t.stream_ms_total > 0 && (
                            <div
                              className="stat-split-seg"
                              style={{
                                width: `${(t.stream_ms_total / splitTotal) * 100}%`,
                                background: "var(--accent)",
                              }}
                            />
                          )}
                          {t.tool_exec_ms_total > 0 && (
                            <div
                              className="stat-split-seg"
                              style={{
                                width: `${(t.tool_exec_ms_total / splitTotal) * 100}%`,
                                background: "var(--green)",
                              }}
                            />
                          )}
                          {t.wait_ms_total > 0 && (
                            <div
                              className="stat-split-seg"
                              style={{
                                width: `${(t.wait_ms_total / splitTotal) * 100}%`,
                                background: "var(--text-3)",
                              }}
                            />
                          )}
                        </div>
                        <div className="diag-split-legend">
                          <div className="diag-split-item">
                            <span className="stat-dot" style={{ background: "var(--amber)" }} />
                            TTFT <strong className="mono">{formatDuration(t.ttft_ms_total)}</strong>
                          </div>
                          <div className="diag-split-item">
                            <span className="stat-dot" style={{ background: "var(--accent)" }} />
                            Stream <strong className="mono">{formatDuration(t.stream_ms_total)}</strong>
                          </div>
                          <div className="diag-split-item">
                            <span className="stat-dot" style={{ background: "var(--green)" }} />
                            Tools <strong className="mono">{formatDuration(t.tool_exec_ms_total)}</strong>
                          </div>
                          <div className="diag-split-item">
                            <span className="stat-dot" style={{ background: "var(--text-3)" }} />
                            Wait <strong className="mono">{formatDuration(t.wait_ms_total)}</strong>
                          </div>
                        </div>
                      </div>

                      <div className="wf-turn-list">
                        {t.turns.map((turn) => {
                          const open = diagSheet.expanded.has(turn.index);
                          return (
                            <div key={turn.run_id} className="wf-turn-card">
                              <button
                                type="button"
                                className="wf-turn-head"
                                onClick={() =>
                                  setDiagSheet((prev) => {
                                    if (!prev) return prev;
                                    const next = new Set(prev.expanded);
                                    if (next.has(turn.index)) next.delete(turn.index);
                                    else next.add(turn.index);
                                    return { ...prev, expanded: next };
                                  })
                                }
                              >
                                <span className="wf-turn-chevron">
                                  {open ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
                                </span>
                                <span className="wf-turn-idx mono">T{turn.index}</span>
                                <span className="wf-turn-prompt">
                                  {turn.prompt || "(no prompt)"}
                                </span>
                                <strong className="mono" style={{ fontSize: 11.5 }}>
                                  {formatDuration(turn.total_ms)}
                                </strong>
                              </button>
                              {open && (
                                <div className="wf-body">
                                  {turn.spans.map((sp) => (
                                    <div key={sp.operation_id} className="mobile-wf-row mono">
                                      <span
                                        className="stat-dot"
                                        style={{
                                          background: sp.failed
                                            ? "var(--red)"
                                            : sp.kind === "tool"
                                              ? "var(--green)"
                                              : "var(--accent)",
                                        }}
                                      />
                                      <span className="mobile-wf-name">
                                        {sp.kind === "tool"
                                          ? `${sp.name}${sp.detail ? ` · ${sp.detail}` : ""}`
                                          : `${sp.name} · ${shortModelName(sp.model ?? sp.detail)}`}
                                      </span>
                                      <span style={{ color: "var(--text-3)" }}>
                                        {sp.kind !== "tool" && sp.cache_hit_pct !== null
                                          ? `${formatTokens(sp.input_tokens + sp.cache_read_tokens + sp.cache_write_tokens)} · ${Math.round(sp.cache_hit_pct)}%`
                                          : sp.state}
                                      </span>
                                      <strong
                                        style={{
                                          color: sp.failed ? "var(--red-text)" : "var(--text)",
                                        }}
                                      >
                                        {formatDuration(sp.duration_ms)}
                                      </strong>
                                    </div>
                                  ))}
                                </div>
                              )}
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  );
                })()
              ) : null}
            </div>
          </div>
        </div>
      )}

      {/* Full output / image inspector sheet */}
      {inspector && (
        <div
          className="mobile-sheet-backdrop"
          onClick={() => setInspector(null)}
        >
          <div className="mobile-sheet" onClick={(e) => e.stopPropagation()}>
            <div className="mobile-sheet-head">
              <span className="mobile-sheet-title">{inspector.title}</span>
              <button
                type="button"
                className="btn-ghost mobile-icon-btn"
                onClick={() => setInspector(null)}
              >
                <X size={18} />
              </button>
            </div>
            <div className="mobile-sheet-body">
              {inspector.imageUrl ? (
                <img
                  src={inspector.imageUrl}
                  alt={inspector.title}
                  style={{
                    width: "100%",
                    borderRadius: 10,
                    objectFit: "contain",
                  }}
                />
              ) : inspector.markdown && inspector.text ? (
                <Markdown content={inspector.text} />
              ) : (
                <pre className="mobile-inspector-pre">
                  {inspector.text ?? ""}
                </pre>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
