import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { ChevronLeft, ChevronRight, FileText, Folder, GitBranch, RefreshCw, Square, Terminal } from "lucide-react";
import { Button } from "@bob/ui/components/Button";
import { IconButton } from "@bob/ui/components/IconButton";
import type { JobSummary } from "@bob/ui/types/bob";
import { cleanErrorText, formatBytes, formatToolBody, formatToolText, workspaceName } from "@bob/ui/utils/format";
import { highlightCode, languageForPath } from "@bob/ui/utils/highlight";
import { remoteApi } from "../api/remote";
import "./WorkspaceViews.css";

export interface WorkspaceSelection {
  scope?: string;
  file?: { path: string; is_dir: boolean };
  change?: string;
  job?: string;
}

interface WorkspaceViewsProps {
  view: "files" | "changes" | "jobs";
  workspace: string;
  sessionId: string;
  hostId?: string | null;
  jobs: JobSummary[];
  initialJobId?: string | null;
  readOnly: boolean;
  onRefresh?: () => void;
  selectionRef?: RefObject<WorkspaceSelection>;
}

export function WorkspaceViews(props: WorkspaceViewsProps) {
  const scope = JSON.stringify([props.hostId, props.sessionId, props.workspace]);
  return (
    <div className="mobile-workspace">
      <WorkspaceContent key={JSON.stringify([scope, props.view, props.initialJobId])} {...props} scope={scope} />
    </div>
  );
}

function WorkspaceContent({
  view, scope, workspace, sessionId, hostId, jobs, initialJobId, readOnly, onRefresh, selectionRef,
}: WorkspaceViewsProps & { scope: string }) {
  const [selection, setSelection] = useState<WorkspaceSelection>(() => {
    const saved = selectionRef?.current;
    const current = saved?.scope === scope ? saved : { scope };
    return view === "jobs" && initialJobId ? { ...current, job: initialJobId } : current;
  });
  useEffect(() => {
    if (selectionRef) selectionRef.current = selection;
  }, [selectionRef, selection]);

  const { file, change } = selection;
  const path = file?.path ?? "";
  const listDir = useCallback(() => remoteApi.listWorkspaceDir(workspace, path || null, hostId), [workspace, path, hostId]);
  const readFile = useCallback(() => remoteApi.readWorkspaceFile(workspace, path, hostId), [workspace, path, hostId]);
  const gitStatus = useCallback(() => remoteApi.getGitStatus(workspace), [workspace]);
  const gitDiff = useCallback(() => remoteApi.getGitDiff(workspace, change), [workspace, change]);

  if (view === "files") {
    const up = () => setSelection({ ...selection, file: { path: path.split("/").slice(0, -1).join("/"), is_dir: true } });
    if (file && !file.is_dir) {
      return (
        <Resource key={`file:${path}`} title={path} back={up} load={readFile}>
          {data => <>
            <div className="mw-note">
              {formatBytes(data.size)}{!data.is_binary && ` · ${data.line_count} lines`}
              {data.truncated && " · Preview truncated"}
            </div>
            {data.is_binary ? <div className="mw-note">Binary file. No text preview.</div> :
              <Code text={data.content} language={languageForPath(path)} empty="Empty file" />}
          </>}
        </Resource>
      );
    }
    return (
      <Resource key={`dir:${path}`} title={path || workspaceName(workspace)} back={path ? up : undefined} load={listDir}>
        {entries => entries.length === 0 ? <div className="mw-note">Empty folder</div> : entries.map(entry => (
          <button key={entry.path} className="mw-row" onClick={() => setSelection({
            ...selection, file: { path: entry.path, is_dir: entry.is_dir },
          })}>
            {entry.is_dir ? <Folder size={18} color="var(--accent-text)" /> : <FileText size={18} />}
            <span className={entry.ignored ? "mw-muted" : undefined}>{entry.name}</span>
            {entry.is_dir ? <ChevronRight size={16} /> : <small>{formatBytes(entry.size)}</small>}
          </button>
        ))}
      </Resource>
    );
  }

  if (view === "changes") {
    if (change) {
      return (
        <Resource key={`diff:${change}`} title={change} back={() => setSelection({ ...selection, change: undefined })} load={gitDiff}>
          {text => <Code text={text} language="diff" empty="No diff available for this file." />}
        </Resource>
      );
    }
    return (
      <Resource key="status" title={workspaceName(workspace)} load={gitStatus}>
        {status => !status.is_repo ? <div className="mw-note">Not a Git repository</div> : <>
          <div className="mw-note">
            <GitBranch size={14} /> {status.branch || "Detached HEAD"} · {status.dirty} changed
            {status.ahead > 0 && ` · ↑${status.ahead}`}{status.behind > 0 && ` · ↓${status.behind}`}
          </div>
          {!status.files.length && <div className="mw-note">Working tree clean</div>}
          {status.files.map(item => (
            <button key={item.path} className="mw-row" onClick={() => setSelection({ ...selection, change: item.path })}>
              <span>{item.path}<small>{item.status}{item.staged && (item.unstaged ? " · partially staged" : " · staged")}</small></span>
              <ChevronRight size={16} />
            </button>
          ))}
        </>}
      </Resource>
    );
  }

  const shell = jobs.filter(j => j.session === sessionId && j.kind === "shell")
    .sort((a, b) => Number(active(b)) - Number(active(a)) || b.started_at - a.started_at);
  const job = shell.find(j => j.id === selection.job);
  if (job) {
    return <JobDetail key={job.id} job={job} hostId={hostId} readOnly={readOnly} onRefresh={onRefresh}
      back={() => setSelection({ ...selection, job: undefined })} />;
  }
  return (
    <div className="mw-scroll">
      {!shell.length && <div className="mw-note">No shell jobs in this session</div>}
      {shell.map(j => (
        <button key={j.id} className="mw-row" onClick={() => setSelection({ ...selection, job: j.id })}>
          <Terminal size={18} />
          <span>{formatToolText(j.title)}</span>
          <small className={active(j) ? "mw-active" : j.state === "failed" ? "mw-error" : undefined}>{j.state}</small>
          <ChevronRight size={16} />
        </button>
      ))}
    </div>
  );
}

function active({ state }: JobSummary) {
  return state === "running" || state === "queued" || state === "stopping";
}

function JobDetail({ job, hostId, readOnly, onRefresh, back }: Pick<WorkspaceViewsProps, "hostId" | "readOnly" | "onRefresh"> & {
  job: JobSummary;
  back: () => void;
}) {
  const [command, setCommand] = useState("");
  useEffect(() => {
    if (!job.operation) return;
    let cancelled = false;
    remoteApi.getToolInput(job.operation, job.session, hostId).then(input => {
      if (!cancelled && input && typeof input === "object" && "command" in input && typeof input.command === "string") {
        setCommand(input.command);
      }
    }).catch(() => {});
    return () => { cancelled = true; };
  }, [job.operation, job.session, hostId]);
  const [stopping, setStopping] = useState(false);
  const [error, setError] = useState("");
  const load = useCallback(() => remoteApi.getJobOutput(job.id, job.session), [job.id, job.session]);
  const live = active(job);
  const refresh = useRef(onRefresh);
  useEffect(() => {
    refresh.current = onRefresh;
    return () => { refresh.current = undefined; };
  }, [onRefresh]);
  const stop = async () => {
    setError("");
    setStopping(true);
    try {
      await remoteApi.stopJob(job.id, job.session);
      refresh.current?.();
    } catch (err) {
      setError(cleanErrorText(String(err)));
      setStopping(false);
    }
  };
  return (
    <Resource title={`${job.state} · ${command || formatToolText(job.title)}`} load={load} back={back} poll={live && !readOnly}
      notice={error}
      action={live && !readOnly && (
        <Button compact variant="danger" onClick={stop} busy={stopping || job.state === "stopping"}>
          <Square size={13} /> Stop
        </Button>
      )}>
      {raw => (
        <Code text={formatToolBody(job.kind, raw, job.state === "failed")}
          empty={live ? "Waiting for output…" : "No output"} />
      )}
    </Resource>
  );
}

function Resource<T>({ title, load, back, action, notice, poll = false, children }: {
  title: string;
  load: () => Promise<T>;
  back?: () => void;
  action?: ReactNode;
  notice?: string;
  poll?: boolean;
  children: (data: T) => ReactNode;
}) {
  const [data, setData] = useState<T>();
  const [error, setError] = useState("");
  const [revision, setRevision] = useState(0);
  const [refreshing, setRefreshing] = useState(true);
  const scroll = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  useEffect(() => {
    let cancelled = false;
    let busy = false;
    let timer: number;
    const update = async () => {
      window.clearTimeout(timer);
      if (busy || document.hidden) return;
      busy = true;
      try {
        const value = await load();
        if (cancelled) return;
        setData(value);
        setError("");
      } catch (err) {
        if (!cancelled) setError(cleanErrorText(String(err)));
      } finally {
        busy = false;
        if (!cancelled) {
          setRefreshing(false);
          if (poll && !document.hidden) timer = window.setTimeout(update, 1500);
        }
      }
    };
    void update();
    document.addEventListener("visibilitychange", update);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
      document.removeEventListener("visibilitychange", update);
    };
  }, [load, poll, revision]);
  useEffect(() => {
    if (poll && follow.current && scroll.current) scroll.current.scrollTop = scroll.current.scrollHeight;
  }, [data, poll]);
  return <>
    <div className="mw-toolbar">
      {back && <IconButton label="Back" onClick={back}><ChevronLeft size={20} /></IconButton>}
      <span>{title}</span>
      {action}
      <IconButton label="Refresh" busy={refreshing} onClick={() => {
        setRefreshing(true);
        setRevision(r => r + 1);
      }}>
        <RefreshCw size={17} />
      </IconButton>
    </div>
    {notice && <div role="alert" className="mw-note mw-error">{notice}</div>}
    <div className="mw-scroll" ref={scroll} onScroll={event => {
      const el = event.currentTarget;
      follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 32;
    }}>
      {error && <div className="mw-note mw-error" role="alert">{error}</div>}
      {data !== undefined ? children(data) : !error && <div className="mw-note" role="status">Loading…</div>}
    </div>
  </>;
}

function Code({ text, language, empty }: { text: string; language?: string | null; empty: string }) {
  const html = useMemo(() => highlightCode(text, language), [text, language]);
  if (!text) return <div className="mw-note">{empty}</div>;
  return html ? <pre className="mw-code hljs" dangerouslySetInnerHTML={{ __html: html }} /> : <pre className="mw-code">{text}</pre>;
}
