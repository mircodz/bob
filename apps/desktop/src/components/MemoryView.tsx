import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRightLeft,
  Brain,
  Check,
  Eye,
  EyeOff,
  FolderGit2,
  Globe,
  Loader2,
  Pencil,
  Pin,
  PinOff,
  Plus,
  RotateCcw,
  Trash2,
  X,
} from "lucide-react";
import { api } from "../api/tauri";
import type { MemoryItemDto, MemorySnapshotDto } from "../types/bob";
import { formatRelativeTime, workspaceName } from "../utils/format";

interface MemoryViewProps {
  workspace: string | null;
}

type ScopeTab = "repo" | "global" | "all";

export const MemoryView: React.FC<MemoryViewProps> = ({ workspace }) => {
  const [snapshot, setSnapshot] = useState<MemorySnapshotDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<ScopeTab>(workspace ? "repo" : "global");

  // Inline create state
  const [adding, setAdding] = useState(false);
  const [addScope, setAddScope] = useState<"repo" | "global">(workspace ? "repo" : "global");
  const [addText, setAddText] = useState("");
  const [addSaving, setAddSaving] = useState(false);
  const addInputRef = useRef<HTMLTextAreaElement | null>(null);

  // Inline edit state
  const [editingId, setEditingId] = useState<number | null>(null);
  const [editText, setEditText] = useState("");
  const [busyId, setBusyId] = useState<number | null>(null);
  const editInputRef = useRef<HTMLTextAreaElement | null>(null);

  // Instant delete undo toast
  const [deletedItem, setDeletedItem] = useState<MemoryItemDto | null>(null);
  const undoTimerRef = useRef<number | null>(null);
  const loadReqIdRef = useRef(0);

  const loadMemories = useCallback(async () => {
    const reqId = ++loadReqIdRef.current;
    setLoading(true);
    setError(null);
    try {
      const res = await api.listMemories(workspace);
      if (loadReqIdRef.current === reqId) {
        setSnapshot(res);
      }
    } catch (e) {
      if (loadReqIdRef.current === reqId) {
        setError(String(e));
      }
    } finally {
      if (loadReqIdRef.current === reqId) {
        setLoading(false);
      }
    }
  }, [workspace]);

  useEffect(() => {
    void loadMemories();
  }, [loadMemories]);

  // If no active repo exists, fall back from "repo" tab to "global"
  useEffect(() => {
    if (snapshot && !snapshot.active_repo && tab === "repo") {
      setTab("global");
    }
  }, [snapshot, tab]);

  useEffect(() => {
    if (adding) {
      window.requestAnimationFrame(() => addInputRef.current?.focus());
    }
  }, [adding]);

  useEffect(() => {
    if (editingId !== null) {
      window.requestAnimationFrame(() => {
        const el = editInputRef.current;
        if (el) {
          el.focus();
          el.setSelectionRange(el.value.length, el.value.length);
        }
      });
    }
  }, [editingId]);

  useEffect(() => {
    return () => {
      if (undoTimerRef.current !== null) window.clearTimeout(undoTimerRef.current);
    };
  }, []);

  const activeRepo = snapshot?.active_repo ?? null;
  const maxEntryChars = snapshot?.max_entry_chars ?? 2048;
  const limitChars = snapshot?.context_limit_chars ?? 8000;

  const { repoEntries, globalEntries, allGroups, activeInPromptCount, overflowedCount } =
    useMemo(() => {
      const entries = snapshot?.entries ?? [];
      const repo: MemoryItemDto[] = [];
      const global: MemoryItemDto[] = [];
      const byRepo = new Map<string, MemoryItemDto[]>();

      for (const item of entries) {
        if (item.scope === "global") {
          global.push(item);
        } else {
          const dir = item.directory ?? "";
          if (activeRepo && dir === activeRepo) {
            repo.push(item);
          }
          const list = byRepo.get(dir) ?? [];
          list.push(item);
          byRepo.set(dir, list);
        }
      }

      const groups: Array<{
        key: string;
        label: string;
        path: string | null;
        isGlobal: boolean;
        isCurrent: boolean;
        items: MemoryItemDto[];
      }> = [];

      if (activeRepo) {
        const currentItems = byRepo.get(activeRepo) ?? [];
        if (currentItems.length > 0) {
          groups.push({
            key: `repo:${activeRepo}`,
            label: workspaceName(activeRepo),
            path: activeRepo,
            isGlobal: false,
            isCurrent: true,
            items: currentItems,
          });
        }
      }

      if (global.length > 0) {
        groups.push({
          key: "global",
          label: "Global",
          path: null,
          isGlobal: true,
          isCurrent: false,
          items: global,
        });
      }

      const otherRepos = Array.from(byRepo.entries())
        .filter(([dir]) => dir !== activeRepo)
        .sort((a, b) => workspaceName(a[0]).localeCompare(workspaceName(b[0])));
      for (const [dir, items] of otherRepos) {
        groups.push({
          key: `repo:${dir}`,
          label: workspaceName(dir) || dir || "Unknown project",
          path: dir,
          isGlobal: false,
          isCurrent: false,
          items,
        });
      }

      const relevantForPrompt = [...repo, ...global];
      const inPrompt = relevantForPrompt.filter((e) => e.in_prompt).length;
      const overflowed = relevantForPrompt.filter((e) => e.enabled && !e.in_prompt).length;

      return {
        repoEntries: repo,
        globalEntries: global,
        allGroups: groups,
        activeInPromptCount: inPrompt,
        overflowedCount: overflowed,
      };
    }, [activeRepo, snapshot]);

  const openAddForm = () => {
    setError(null);
    setAddScope(tab === "global" || !activeRepo ? "global" : "repo");
    setAddText("");
    setAdding(true);
  };

  const handleCreate = async () => {
    const trimmed = addText.trim();
    if (!trimmed || addSaving) return;
    setAddSaving(true);
    setError(null);
    try {
      const targetScope = addScope === "repo" && activeRepo ? "repo" : "global";
      const next = await api.createMemory({
        scope: targetScope,
        directory: targetScope === "repo" ? activeRepo : null,
        content: trimmed,
        activeWorkspace: workspace,
      });
      loadReqIdRef.current += 1;
      setSnapshot(next);
      setAddText("");
      setAdding(false);
      if (tab !== "all") {
        setTab(targetScope);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setAddSaving(false);
    }
  };

  const startEdit = (item: MemoryItemDto) => {
    setError(null);
    setEditingId(item.id);
    setEditText(item.content);
  };

  const handleSaveEdit = async (id: number) => {
    const trimmed = editText.trim();
    if (!trimmed || busyId !== null) return;
    setBusyId(id);
    setError(null);
    try {
      const next = await api.updateMemory(id, trimmed, workspace);
      loadReqIdRef.current += 1;
      setSnapshot(next);
      setEditingId(null);
      setEditText("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleTogglePin = async (item: MemoryItemDto) => {
    if (busyId !== null) return;
    setBusyId(item.id);
    setError(null);
    try {
      const next = await api.setMemoryPinned(item.id, !item.pinned, workspace);
      loadReqIdRef.current += 1;
      setSnapshot(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleToggleEnabled = async (item: MemoryItemDto) => {
    if (busyId !== null) return;
    setBusyId(item.id);
    setError(null);
    try {
      const next = await api.setMemoryEnabled(item.id, !item.enabled, workspace);
      loadReqIdRef.current += 1;
      setSnapshot(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleMoveScope = async (item: MemoryItemDto) => {
    if (busyId !== null) return;
    const targetScope: "global" | "repo" = item.scope === "global" ? "repo" : "global";
    if (targetScope === "repo" && !activeRepo) return;
    setBusyId(item.id);
    setError(null);
    try {
      const next = await api.moveMemoryScope(
        item.id,
        targetScope,
        targetScope === "repo" ? activeRepo : null,
        workspace
      );
      loadReqIdRef.current += 1;
      setSnapshot(next);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (item: MemoryItemDto) => {
    if (busyId !== null) return;
    setBusyId(item.id);
    setError(null);
    try {
      const next = await api.deleteMemory(item.id, workspace);
      loadReqIdRef.current += 1;
      setSnapshot(next);
      if (editingId === item.id) {
        setEditingId(null);
        setEditText("");
      }
      setDeletedItem(item);
      if (undoTimerRef.current !== null) window.clearTimeout(undoTimerRef.current);
      undoTimerRef.current = window.setTimeout(() => {
        setDeletedItem(null);
      }, 6500);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
    }
  };

  const handleUndoDelete = async () => {
    if (!deletedItem) return;
    const item = deletedItem;
    setDeletedItem(null);
    if (undoTimerRef.current !== null) {
      window.clearTimeout(undoTimerRef.current);
      undoTimerRef.current = null;
    }
    setError(null);
    try {
      const next = await api.createMemory({
        scope: item.scope,
        directory: item.directory,
        content: item.content,
        pinned: item.pinned,
        enabled: item.enabled,
        activeWorkspace: workspace,
      });
      loadReqIdRef.current += 1;
      setSnapshot(next);
    } catch (e) {
      setError(String(e));
    }
  };

  const renderCard = (item: MemoryItemDto) => {
    const isEditing = editingId === item.id;
    const isBusy = busyId === item.id;
    const isRelevantScope =
      item.scope === "global" || (activeRepo !== null && item.directory === activeRepo);
    const isOverflowed = isRelevantScope && item.enabled && !item.in_prompt;
    const canMoveToRepo = item.scope === "global" && Boolean(activeRepo);
    const canMoveToGlobal = item.scope === "repo";
    const stamp = item.updated_at || item.created_at;

    return (
      <div
        key={item.id}
        className={`memory-card ${!item.enabled ? "paused" : ""} ${
          item.pinned ? "pinned" : ""
        }`}
      >
        <div className="memory-card-top">
          <div className="memory-card-meta">
            {item.pinned && (
              <span className="badge badge-accent">
                <Pin size={10} />
                Pinned
              </span>
            )}
            {!item.enabled && <span className="badge badge-neutral">Paused</span>}
            {isOverflowed && (
              <span
                className="badge badge-warn"
                title={`Past the ${limitChars.toLocaleString()}-character prompt budget for this workspace. Pin it or remove older memories to include it.`}
              >
                Overflowed
              </span>
            )}
            <span className="memory-meta-quiet mono">#{item.id}</span>
            {stamp > 0 && (
              <span className="memory-meta-quiet">
                {formatRelativeTime(stamp > 1e12 ? Math.floor(stamp / 1000) : stamp)}
              </span>
            )}
          </div>

          {!isEditing && (
            <div className="memory-card-actions">
              <button
                type="button"
                className={`btn-ghost memory-icon-btn ${item.pinned ? "active" : ""}`}
                disabled={isBusy}
                onClick={() => void handleTogglePin(item)}
                title={
                  item.pinned
                    ? "Unpin memory"
                    : "Pin memory (prioritized inside the prompt budget)"
                }
              >
                {item.pinned ? <PinOff size={13} /> : <Pin size={13} />}
              </button>
              <button
                type="button"
                className="btn-ghost memory-icon-btn"
                disabled={isBusy}
                onClick={() => void handleToggleEnabled(item)}
                title={
                  item.enabled
                    ? "Pause memory (keep saved, exclude from prompts)"
                    : "Re-enable memory in prompts"
                }
              >
                {item.enabled ? <EyeOff size={13} /> : <Eye size={13} />}
              </button>
              {(canMoveToGlobal || canMoveToRepo) && (
                <button
                  type="button"
                  className="btn-ghost memory-icon-btn"
                  disabled={isBusy}
                  onClick={() => void handleMoveScope(item)}
                  title={
                    canMoveToGlobal
                      ? "Move to Global (applies to every repo)"
                      : `Move to ${workspaceName(activeRepo ?? "")}`
                  }
                >
                  <ArrowRightLeft size={13} />
                </button>
              )}
              <button
                type="button"
                className="btn-ghost memory-icon-btn"
                disabled={isBusy}
                onClick={() => startEdit(item)}
                title="Edit memory"
              >
                <Pencil size={13} />
              </button>
              <button
                type="button"
                className="btn-ghost memory-icon-btn danger"
                disabled={isBusy}
                onClick={() => void handleDelete(item)}
                title="Delete memory"
              >
                <Trash2 size={13} />
              </button>
            </div>
          )}
        </div>

        {isEditing ? (
          <div className="memory-edit-box">
            <textarea
              ref={editInputRef}
              className="memory-textarea"
              rows={3}
              maxLength={maxEntryChars}
              value={editText}
              onChange={(e) => setEditText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  setEditingId(null);
                  setEditText("");
                } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  void handleSaveEdit(item.id);
                }
              }}
            />
            <div className="memory-edit-foot">
              <span className="memory-char-count mono">
                {editText.trim().length} / {maxEntryChars}
              </span>
              <div style={{ display: "flex", gap: 6 }}>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => {
                    setEditingId(null);
                    setEditText("");
                  }}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className="btn-primary"
                  style={{ height: 28, fontSize: 12 }}
                  disabled={isBusy || !editText.trim()}
                  onClick={() => void handleSaveEdit(item.id)}
                >
                  {isBusy ? <Loader2 size={12} className="spin" /> : <Check size={12} />}
                  Save
                </button>
              </div>
            </div>
          </div>
        ) : (
          <div
            className="memory-card-body"
            onDoubleClick={() => startEdit(item)}
            title="Double-click to edit"
          >
            {item.content}
          </div>
        )}
      </div>
    );
  };

  if (loading && !snapshot) {
    return (
      <div className="empty-state">
        <Loader2 size={20} className="spin" color="var(--text-3)" />
        <span>Loading memories…</span>
      </div>
    );
  }

  const totalCount = snapshot?.entries.length ?? 0;
  const usedChars = snapshot?.context_used_chars ?? 0;
  const budgetPct = Math.min(100, Math.round((usedChars / Math.max(1, limitChars)) * 100));
  const budgetTone = budgetPct >= 95 ? "danger" : budgetPct >= 80 ? "warn" : "";

  return (
    <div className="stats-scroll memory-view-wrap">
      <div className="stats-container memory-container">
        <div className="stats-header">
          <div>
            <h1 className="stats-title">Memories</h1>
            <p className="stats-sub">
              Durable facts and preferences injected as advisory context for{" "}
              {activeRepo ? (
                <span className="mono">{workspaceName(activeRepo)}</span>
              ) : (
                "your sessions"
              )}
              .
            </p>
          </div>
          <button type="button" className="btn-primary" onClick={openAddForm}>
            <Plus size={14} />
            Add memory
          </button>
        </div>

        {error && (
          <div className="banner-strip error" style={{ borderRadius: "var(--radius-md)" }}>
            <span>{error}</span>
            <button
              type="button"
              className="btn-ghost"
              style={{ height: 22, padding: "0 4px" }}
              onClick={() => setError(null)}
            >
              <X size={13} />
            </button>
          </div>
        )}

        <div className="memory-toolbar">
          <div className="memory-scope-tabs" role="tablist">
            {activeRepo && (
              <button
                type="button"
                role="tab"
                aria-selected={tab === "repo"}
                className={`memory-scope-tab ${tab === "repo" ? "active" : ""}`}
                onClick={() => setTab("repo")}
                title={activeRepo}
              >
                <FolderGit2 size={13} />
                <span>{workspaceName(activeRepo)}</span>
                <span className="memory-tab-count mono">{repoEntries.length}</span>
              </button>
            )}
            <button
              type="button"
              role="tab"
              aria-selected={tab === "global"}
              className={`memory-scope-tab ${tab === "global" ? "active" : ""}`}
              onClick={() => setTab("global")}
            >
              <Globe size={13} />
              <span>Global</span>
              <span className="memory-tab-count mono">{globalEntries.length}</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === "all"}
              className={`memory-scope-tab ${tab === "all" ? "active" : ""}`}
              onClick={() => setTab("all")}
            >
              <Brain size={13} />
              <span>All projects</span>
              <span className="memory-tab-count mono">{totalCount}</span>
            </button>
          </div>

          <div
            className="memory-budget-strip"
            title={`bob injects enabled pinned memories first, then newest repo and global memories up to ${limitChars.toLocaleString()} characters.`}
          >
            <span className="memory-budget-label">Prompt budget</span>
            <div className="budget-bar" style={{ width: 68 }}>
              <div
                className={`budget-bar-fill ${budgetTone}`}
                style={{ width: `${budgetPct}%` }}
              />
            </div>
            <span className="memory-budget-nums mono">
              {usedChars.toLocaleString()} / {limitChars.toLocaleString()}
            </span>
            <span className="memory-budget-meta">
              · {activeInPromptCount} active
              {overflowedCount > 0 ? ` · ${overflowedCount} overflowed` : ""}
            </span>
          </div>
        </div>

        {adding && (
          <div className="memory-add-card">
            <div className="memory-add-head">
              <span style={{ fontWeight: 560, fontSize: 12.8 }}>New memory</span>
              <div className="memory-scope-pills">
                {activeRepo && (
                  <button
                    type="button"
                    className={`pill-btn ${addScope === "repo" ? "active" : ""}`}
                    onClick={() => setAddScope("repo")}
                  >
                    {workspaceName(activeRepo)}
                  </button>
                )}
                <button
                  type="button"
                  className={`pill-btn ${addScope === "global" ? "active" : ""}`}
                  onClick={() => setAddScope("global")}
                >
                  Global
                </button>
              </div>
            </div>
            <textarea
              ref={addInputRef}
              className="memory-textarea"
              rows={3}
              maxLength={maxEntryChars}
              placeholder="Write a durable preference or codebase fact — record why, not just what…"
              value={addText}
              onChange={(e) => setAddText(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") {
                  e.preventDefault();
                  setAdding(false);
                  setAddText("");
                } else if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  void handleCreate();
                }
              }}
            />
            <div className="memory-edit-foot">
              <span className="memory-char-count mono">
                {addText.trim().length} / {maxEntryChars}
              </span>
              <div style={{ display: "flex", gap: 6 }}>
                <button
                  type="button"
                  className="btn-ghost"
                  onClick={() => {
                    setAdding(false);
                    setAddText("");
                  }}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className="btn-primary"
                  style={{ height: 28, fontSize: 12 }}
                  disabled={addSaving || !addText.trim()}
                  onClick={() => void handleCreate()}
                >
                  {addSaving ? <Loader2 size={12} className="spin" /> : <Check size={12} />}
                  Save memory
                </button>
              </div>
            </div>
          </div>
        )}

        {tab === "repo" && (
          <div className="memory-list">
            {repoEntries.length === 0 ? (
              <div className="memory-empty">
                <p>
                  No memories saved for{" "}
                  <span className="mono">{workspaceName(activeRepo ?? "")}</span> yet.
                </p>
                <button type="button" className="btn-secondary" onClick={openAddForm}>
                  <Plus size={13} />
                  Add a project memory
                </button>
              </div>
            ) : (
              repoEntries.map((item) => renderCard(item))
            )}
          </div>
        )}

        {tab === "global" && (
          <div className="memory-list">
            {globalEntries.length === 0 ? (
              <div className="memory-empty">
                <p>
                  No global memories yet. Add preferences here that should apply across every
                  repository.
                </p>
                <button type="button" className="btn-secondary" onClick={openAddForm}>
                  <Plus size={13} />
                  Add a global memory
                </button>
              </div>
            ) : (
              globalEntries.map((item) => renderCard(item))
            )}
          </div>
        )}

        {tab === "all" && (
          <div className="memory-groups">
            {allGroups.length === 0 ? (
              <div className="memory-empty">
                <p>No memories saved yet.</p>
                <button type="button" className="btn-secondary" onClick={openAddForm}>
                  <Plus size={13} />
                  Add your first memory
                </button>
              </div>
            ) : (
              allGroups.map((group) => (
                <section key={group.key} className="memory-group">
                  <div className="memory-group-head">
                    <div className="memory-group-title">
                      {group.isGlobal ? (
                        <Globe size={13} color="var(--text-2)" />
                      ) : (
                        <FolderGit2 size={13} color="var(--text-2)" />
                      )}
                      <span>{group.label}</span>
                      {group.isCurrent && <span className="badge badge-accent">Current</span>}
                      <span className="memory-tab-count mono">{group.items.length}</span>
                    </div>
                    {group.path && (
                      <span className="memory-group-path mono" title={group.path}>
                        {group.path}
                      </span>
                    )}
                  </div>
                  <div className="memory-list">
                    {group.items.map((item) => renderCard(item))}
                  </div>
                </section>
              ))
            )}
          </div>
        )}
      </div>

      {deletedItem && (
        <div className="memory-undo-toast" role="status">
          <span>Deleted memory #{deletedItem.id}</span>
          <button
            type="button"
            className="btn-secondary"
            style={{ height: 24, fontSize: 11.5, padding: "0 9px" }}
            onClick={() => void handleUndoDelete()}
          >
            <RotateCcw size={11} />
            Undo
          </button>
        </div>
      )}
    </div>
  );
};
