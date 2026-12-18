import React, { useCallback, useEffect, useRef, useState } from "react";
import {
  ArrowRight,
  Check,
  Copy,
  Laptop,
  Link2,
  Loader2,
  PlugZap,
  Power,
  QrCode,
  RefreshCw,
  Server,
  ShieldCheck,
  Smartphone,
  Trash2,
  Unplug,
} from "lucide-react";
import {
  api,
  type MachineStatusDto,
  type PairTicketDto,
  type RemoteDeviceDto,
  type RemoteStatusDto,
} from "../api/tauri";
import { formatRelativeTime } from "../utils/format";

interface RemoteModalProps {
  initialSection?: "machines" | "host";
  machines?: MachineStatusDto[];
  activeHostId?: string;
  onSelectMachine?: (hostId: string) => void;
  onRefreshMachines?: () => Promise<void> | void;
  onStatusChange?: (status: RemoteStatusDto) => void;
}

function shortId(id: string): string {
  return id.length > 14 ? `${id.slice(0, 8)}…${id.slice(-4)}` : id;
}

function formatCountdown(secs: number): string {
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${m}:${s.toString().padStart(2, "0")}`;
}

export const RemoteModal: React.FC<RemoteModalProps> = ({
  initialSection = "machines",
  machines = [],
  activeHostId = "local",
  onSelectMachine,
  onRefreshMachines,
  onStatusChange,
}) => {
  const [section, setSection] = useState<"machines" | "host">(initialSection);
  const [status, setStatus] = useState<RemoteStatusDto | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Client pairing state (connecting to another bob machine)
  const [ticketUri, setTicketUri] = useState("");
  const [deviceLabel, setDeviceLabel] = useState("");
  const [pairedHostSuccess, setPairedHostSuccess] = useState<MachineStatusDto | null>(null);

  // Host pairing state (letting phones or other Desktops pair with this machine)
  const [ticket, setTicket] = useState<PairTicketDto | null>(null);
  const [remainingSecs, setRemainingSecs] = useState(0);
  const [copied, setCopied] = useState(false);
  const [justPaired, setJustPaired] = useState<RemoteDeviceDto | null>(null);

  const onStatusChangeRef = useRef(onStatusChange);
  onStatusChangeRef.current = onStatusChange;
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    setSection(initialSection);
  }, [initialSection]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const refresh = useCallback(async () => {
    try {
      const s = await api.remoteStatus();
      setStatus(s);
      onStatusChangeRef.current?.(s);
    } catch (err) {
      setError(String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    void onRefreshMachines?.();
  }, [refresh, onRefreshMachines]);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | null = null;
    api
      .onRemotePairEvent((ev) => {
        if (disposed) return;
        if (ev.kind === "paired") {
          setTicket(null);
          setRemainingSecs(0);
          setJustPaired(ev.device);
          setError(null);
          void refresh();
        } else if (ev.kind === "timeout") {
          setTicket(null);
          setRemainingSecs(0);
          setError("Pairing code expired. Generate a new code when ready.");
        } else if (ev.kind === "error") {
          setTicket(null);
          setRemainingSecs(0);
          setError(ev.message);
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
      void api.remoteCancelPair().catch(() => {});
    };
  }, [refresh]);

  const countdownActive = Boolean(ticket) && remainingSecs > 0;
  useEffect(() => {
    if (!countdownActive) return;
    const id = window.setInterval(() => {
      setRemainingSecs((prev) => (prev > 1 ? prev - 1 : 0));
    }, 1000);
    return () => window.clearInterval(id);
  }, [ticket, countdownActive]);

  const handlePairRemoteMachine = async (e: React.FormEvent) => {
    e.preventDefault();
    const raw = ticketUri.trim();
    if (!raw || busy) return;
    setBusy("pair-remote");
    setError(null);
    setPairedHostSuccess(null);
    try {
      const paired = await api.pairMachine(raw, deviceLabel.trim() || null);
      setTicketUri("");
      setPairedHostSuccess(paired);
      await onRefreshMachines?.();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleConnectMachine = async (m: MachineStatusDto) => {
    if (busy) return;
    setBusy(`connect:${m.id}`);
    setError(null);
    try {
      await api.connectMachine(m.id);
      await onRefreshMachines?.();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleDisconnectMachine = async (m: MachineStatusDto) => {
    if (busy) return;
    setBusy(`disconnect:${m.id}`);
    setError(null);
    try {
      await api.disconnectMachine(m.id);
      await onRefreshMachines?.();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleRemoveMachine = async (m: MachineStatusDto) => {
    if (busy) return;
    setBusy(`remove:${m.id}`);
    setError(null);
    try {
      await api.removeMachine(m.id);
      if (activeHostId === m.id) {
        onSelectMachine?.("local");
      }
      await onRefreshMachines?.();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleToggleHost = async () => {
    if (!status || busy) return;
    setBusy(status.running ? "stop" : "start");
    setError(null);
    try {
      const next = status.running
        ? await api.remoteStop()
        : await api.remoteStart();
      setStatus(next);
      onStatusChangeRef.current?.(next);
      if (!next.running) {
        setTicket(null);
        setRemainingSecs(0);
      }
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleStartPair = async () => {
    if (busy) return;
    setBusy("pair");
    setError(null);
    setJustPaired(null);
    setCopied(false);
    try {
      const nextTicket = await api.remoteStartPair(180);
      setTicket(nextTicket);
      setRemainingSecs(nextTicket.expires_in_secs);
      await refresh();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleCancelPair = async () => {
    setTicket(null);
    setRemainingSecs(0);
    await api.remoteCancelPair().catch(() => {});
  };

  const handleCopyLink = async () => {
    if (!ticket) return;
    try {
      await navigator.clipboard.writeText(ticket.url);
      setCopied(true);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopied(false);
      }, 2000);
    } catch {
      setError("Could not copy to clipboard — select the link below manually.");
    }
  };

  const handleRevoke = async (dev: RemoteDeviceDto) => {
    if (busy) return;
    setBusy(`revoke:${dev.endpoint_id}`);
    setError(null);
    try {
      const next = await api.remoteRevokeDevice(dev.endpoint_id);
      setStatus(next);
      onStatusChangeRef.current?.(next);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  const handleToggleService = async () => {
    if (!status || busy) return;
    setBusy("service");
    setError(null);
    try {
      const next = await api.remoteSetService(!status.service_installed);
      setStatus(next);
      onStatusChangeRef.current?.(next);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="settings-panel-stack">
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          gap: 12,
          paddingRight: 28,
        }}
      >
        <h2
          className="modal-title"
          style={{ display: "flex", alignItems: "center", gap: 8 }}
        >
          <Server size={15} color="var(--accent)" />
          Remote Control &amp; Machines
        </h2>
        <div className="settings-seg" role="tablist" aria-label="Remote role">
          <button
            type="button"
            role="tab"
            aria-selected={section === "machines"}
            className={`settings-seg-btn ${section === "machines" ? "active" : ""}`}
            onClick={() => {
              setSection("machines");
              setError(null);
            }}
          >
            <Server size={12} />
            Remote Machines ({machines.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={section === "host"}
            className={`settings-seg-btn ${section === "host" ? "active" : ""}`}
            onClick={() => {
              setSection("host");
              setError(null);
            }}
          >
            <Laptop size={12} />
            This Machine
          </button>
        </div>
      </div>

      {error && (
        <div
          className="banner-strip"
          style={{
            borderRadius: "var(--radius-sm)",
            background: "var(--red-bg)",
            color: "var(--red-text)",
          }}
        >
          {error}
        </div>
      )}

      {section === "machines" ? (
        <>
          <p
            style={{
              margin: 0,
              fontSize: 12.5,
              color: "var(--text-2)",
              lineHeight: 1.5,
            }}
          >
            Control another machine over end-to-end encrypted P2P QUIC — with remote
            sessions, workspace files, git diffs, and interactive PTY terminals. Run{" "}
            <code className="mono">bob pair</code> on the target machine and paste the{" "}
            <code className="mono">bobpair://v2</code> link below.
          </p>

          {pairedHostSuccess && (
            <div
              className="banner-strip"
              style={{
                borderRadius: "var(--radius-sm)",
                background: "var(--green-bg)",
                color: "var(--green-text)",
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 8,
              }}
            >
              <span style={{ display: "flex", alignItems: "center", gap: 8 }}>
                <ShieldCheck size={15} />
                <span>
                  Connected to <strong>{pairedHostSuccess.name}</strong>.
                </span>
              </span>
              {onSelectMachine && (
                <button
                  type="button"
                  className="btn-secondary"
                  style={{ height: 24, fontSize: 11.2, gap: 4 }}
                  onClick={() => onSelectMachine(pairedHostSuccess.id)}
                >
                  Open workspace
                  <ArrowRight size={11} />
                </button>
              )}
            </div>
          )}

          <form
            onSubmit={handlePairRemoteMachine}
            className="settings-section"
          >
            <div className="settings-section-title">
              <Link2 size={13} />
              <span>Pair a Remote Machine</span>
            </div>
            <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
              <input
                type="text"
                className="text-input mono"
                value={ticketUri}
                onChange={(e) => setTicketUri(e.target.value)}
                placeholder="bobpair://v2/…"
                autoComplete="off"
                spellCheck={false}
              />
              <div style={{ display: "flex", gap: 8 }}>
                <input
                  type="text"
                  className="text-input"
                  style={{ flex: 1 }}
                  value={deviceLabel}
                  onChange={(e) => setDeviceLabel(e.target.value)}
                  placeholder="Optional label for this laptop (e.g. Home MacBook)"
                />
                <button
                  type="submit"
                  className="btn-primary"
                  style={{ height: 34, gap: 6, flexShrink: 0 }}
                  disabled={!ticketUri.trim() || busy !== null}
                >
                  {busy === "pair-remote" ? (
                    <>
                      <Loader2 size={13} className="spin" />
                      Pairing…
                    </>
                  ) : (
                    <>
                      <PlugZap size={13} />
                      Pair &amp; Connect
                    </>
                  )}
                </button>
              </div>
            </div>
          </form>

          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
              }}
            >
              <span
                style={{
                  fontSize: 11.5,
                  fontWeight: 650,
                  textTransform: "uppercase",
                  letterSpacing: "0.05em",
                  color: "var(--text-3)",
                }}
              >
                Paired Remote Machines ({machines.length})
              </span>
              <button
                type="button"
                className="btn-ghost"
                style={{ height: 24, fontSize: 11.5, gap: 5 }}
                onClick={() => void onRefreshMachines?.()}
              >
                <RefreshCw size={11} />
                Refresh
              </button>
            </div>

            {machines.length === 0 ? (
              <div
                style={{
                  background: "var(--bg-surface)",
                  borderRadius: "var(--radius-sm)",
                  padding: "16px 12px",
                  fontSize: 12.5,
                  color: "var(--text-3)",
                  textAlign: "center",
                }}
              >
                No remote machines paired yet. Run <code className="mono">bob pair</code> on
                another machine and paste its pairing link above.
              </div>
            ) : (
              machines.map((m) => {
                const isConnected = m.state === "connected";
                const isActive = activeHostId === m.id;
                return (
                  <div
                    key={m.id}
                    style={{
                      background: "var(--bg-surface)",
                      borderRadius: "var(--radius-sm)",
                      padding: "10px 12px",
                      display: "flex",
                      alignItems: "center",
                      gap: 10,
                    }}
                  >
                    <span className={`machine-dot ${m.state}`} />
                    <Server size={15} color="var(--text-2)" style={{ flexShrink: 0 }} />
                    <div style={{ flex: 1, minWidth: 0 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                        <span style={{ fontSize: 13, fontWeight: 600 }}>{m.name}</span>
                        <span className="badge badge-neutral mono">{m.state}</span>
                        {m.os && (
                          <span className="mono" style={{ fontSize: 10.6, color: "var(--text-3)" }}>
                            {m.os}
                            {m.version ? ` · v${m.version}` : ""}
                          </span>
                        )}
                      </div>
                      <div className="mono" style={{ fontSize: 11, color: "var(--text-3)" }}>
                        {shortId(m.id)} · connected {formatRelativeTime(m.last_connected_at)}
                      </div>
                      {m.error && (
                        <div style={{ fontSize: 11.2, color: "var(--red-text)", marginTop: 2 }}>
                          {m.error}
                        </div>
                      )}
                    </div>
                    <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
                      {onSelectMachine && !isActive && (
                        <button
                          type="button"
                          className="btn-secondary"
                          style={{ height: 27, fontSize: 11.5, gap: 4 }}
                          disabled={busy !== null}
                          onClick={() => onSelectMachine(m.id)}
                        >
                          Switch
                          <ArrowRight size={11} />
                        </button>
                      )}
                      {isConnected ? (
                        <button
                          type="button"
                          className="btn-ghost"
                          style={{ height: 27, fontSize: 11.5, gap: 4 }}
                          disabled={busy !== null}
                          onClick={() => void handleDisconnectMachine(m)}
                        >
                          {busy === `disconnect:${m.id}` ? (
                            <Loader2 size={12} className="spin" />
                          ) : (
                            <Unplug size={12} />
                          )}
                          Disconnect
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn-secondary"
                          style={{ height: 27, fontSize: 11.5, gap: 4 }}
                          disabled={busy !== null}
                          onClick={() => void handleConnectMachine(m)}
                        >
                          {busy === `connect:${m.id}` ? (
                            <Loader2 size={12} className="spin" />
                          ) : (
                            <PlugZap size={12} />
                          )}
                          Connect
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{ height: 27, width: 27, padding: 0, color: "var(--red-text)" }}
                        title="Forget machine"
                        disabled={busy !== null}
                        onClick={() => void handleRemoveMachine(m)}
                      >
                        {busy === `remove:${m.id}` ? (
                          <Loader2 size={12} className="spin" />
                        ) : (
                          <Trash2 size={12} />
                        )}
                      </button>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </>
      ) : (
        <>
          <p
            style={{
              margin: 0,
              fontSize: 12.5,
              color: "var(--text-2)",
              lineHeight: 1.5,
            }}
          >
            Allow your phone or another bob Desktop/CLI to control this machine over
            end-to-end encrypted P2P QUIC — with shared live sessions and zero lock
            conflicts.
          </p>

          {justPaired && (
            <div
              className="banner-strip"
              style={{
                borderRadius: "var(--radius-sm)",
                background: "var(--green-bg)",
                color: "var(--green-text)",
                display: "flex",
                alignItems: "center",
                gap: 8,
              }}
            >
              <ShieldCheck size={15} />
              <span>
                Paired <strong>{justPaired.name}</strong>. It can now reconnect anytime.
              </span>
            </div>
          )}

          {loading || !status ? (
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                padding: "18px 0",
                color: "var(--text-3)",
                fontSize: 13,
              }}
            >
              <Loader2 size={15} className="spin" />
              Checking remote host status…
            </div>
          ) : (
            <>
              <div
                style={{
                  background: "var(--bg-surface)",
                  borderRadius: "var(--radius-md)",
                  padding: "12px 14px",
                  display: "flex",
                  alignItems: "center",
                  gap: 12,
                }}
              >
                <div
                  style={{
                    width: 34,
                    height: 34,
                    borderRadius: 9,
                    background: "var(--bg-elevated)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "center",
                    color: status.running ? "var(--green-text)" : "var(--text-3)",
                    flexShrink: 0,
                  }}
                >
                  <Laptop size={17} />
                </div>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: 8,
                      fontSize: 13.5,
                      fontWeight: 600,
                    }}
                  >
                    <span
                      style={{
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }}
                    >
                      {status.machine_name}
                    </span>
                    <span
                      className={`badge ${
                        status.running ? "badge-accent" : "badge-neutral"
                      }`}
                      style={
                        status.running
                          ? {
                              background: "var(--green-bg)",
                              color: "var(--green-text)",
                            }
                          : undefined
                      }
                    >
                      {status.running ? "Online" : "Stopped"}
                    </span>
                  </div>
                  <div
                    className="mono"
                    style={{
                      fontSize: 11.2,
                      color: "var(--text-3)",
                      marginTop: 2,
                    }}
                  >
                    {status.endpoint_id
                      ? `Node ${shortId(status.endpoint_id)}`
                      : "Identity created on first start"}
                    {status.running
                      ? ` · ${status.active_sessions} active ${
                          status.active_sessions === 1 ? "session" : "sessions"
                        }`
                      : ""}
                  </div>
                </div>
                <button
                  type="button"
                  className={status.running ? "btn-secondary" : "btn-primary"}
                  style={{ height: 30, fontSize: 12, gap: 6 }}
                  disabled={busy !== null}
                  onClick={() => void handleToggleHost()}
                >
                  {busy === "start" || busy === "stop" ? (
                    <Loader2 size={13} className="spin" />
                  ) : (
                    <Power size={13} />
                  )}
                  {status.running ? "Stop" : "Start"}
                </button>
              </div>

              {ticket ? (
                <div
                  style={{
                    background: "var(--bg-surface)",
                    borderRadius: "var(--radius-md)",
                    padding: 16,
                    display: "flex",
                    flexDirection: "column",
                    alignItems: "center",
                    gap: 12,
                  }}
                >
                  <div
                    style={{
                      width: "100%",
                      display: "flex",
                      alignItems: "center",
                      justifyContent: "space-between",
                      fontSize: 12.5,
                    }}
                  >
                    <span style={{ fontWeight: 600 }}>
                      Waiting for device to pair…
                    </span>
                    <span className="mono" style={{ color: "var(--text-3)" }}>
                      Expires in {formatCountdown(remainingSecs)}
                    </span>
                  </div>

                  <div
                    style={{
                      background: "#ffffff",
                      padding: 12,
                      borderRadius: 12,
                    }}
                  >
                    <img
                      src={`data:image/svg+xml;charset=utf-8,${encodeURIComponent(
                        ticket.qr_svg
                      )}`}
                      alt="bob pairing QR code"
                      style={{ width: 196, height: 196, display: "block" }}
                    />
                  </div>

                  <div
                    style={{
                      width: "100%",
                      fontSize: 12,
                      color: "var(--text-2)",
                      textAlign: "center",
                    }}
                  >
                    Copy this one-time link and paste it into another{" "}
                    <strong>bob Desktop</strong>, <code className="mono">bob pair --connect</code>,
                    or <strong>bob Remote</strong> on your phone:
                  </div>

                  <div
                    className="mono"
                    style={{
                      width: "100%",
                      boxSizing: "border-box",
                      background: "var(--bg-code)",
                      borderRadius: "var(--radius-sm)",
                      padding: "8px 10px",
                      fontSize: 11,
                      color: "var(--text-2)",
                      wordBreak: "break-all",
                      maxHeight: 68,
                      overflowY: "auto",
                      userSelect: "all",
                    }}
                  >
                    {ticket.url}
                  </div>

                  <div
                    style={{
                      width: "100%",
                      display: "flex",
                      gap: 8,
                      justifyContent: "flex-end",
                    }}
                  >
                    <button
                      type="button"
                      className="btn-secondary"
                      style={{ height: 30, fontSize: 12 }}
                      onClick={() => void handleCancelPair()}
                    >
                      Cancel
                    </button>
                    <button
                      type="button"
                      className="btn-secondary"
                      style={{ height: 30, fontSize: 12, gap: 6 }}
                      disabled={busy !== null}
                      onClick={() => void handleStartPair()}
                    >
                      <RefreshCw size={12} />
                      New Code
                    </button>
                    <button
                      type="button"
                      className="btn-primary"
                      style={{ height: 30, fontSize: 12, gap: 6 }}
                      onClick={() => void handleCopyLink()}
                    >
                      {copied ? <Check size={13} /> : <Copy size={13} />}
                      {copied ? "Copied!" : "Copy Pairing Link"}
                    </button>
                  </div>
                </div>
              ) : (
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 10,
                  }}
                >
                  <button
                    type="button"
                    className="btn-primary"
                    style={{ height: 34, fontSize: 13, gap: 7, flex: 1 }}
                    disabled={busy !== null}
                    onClick={() => void handleStartPair()}
                  >
                    {busy === "pair" ? (
                      <>
                        <Loader2 size={14} className="spin" />
                        Starting pairing…
                      </>
                    ) : (
                      <>
                        <QrCode size={14} />
                        Pair a Device
                      </>
                    )}
                  </button>
                  <button
                    type="button"
                    className="btn-secondary"
                    style={{ height: 34, fontSize: 12, gap: 6 }}
                    disabled={busy !== null}
                    onClick={() => void handleToggleService()}
                    title="Install or remove a background LaunchAgent / service so paired devices can connect even after you close Desktop"
                  >
                    {busy === "service" && <Loader2 size={12} className="spin" />}
                    {status.service_installed
                      ? "Background Service: On"
                      : "Keep Running in Background"}
                  </button>
                </div>
              )}

              <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
                <div
                  style={{
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                  }}
                >
                  <span
                    style={{
                      fontSize: 11.5,
                      fontWeight: 650,
                      textTransform: "uppercase",
                      letterSpacing: "0.05em",
                      color: "var(--text-3)",
                    }}
                  >
                    Trusted Client Devices ({status.devices.length})
                  </span>
                  <button
                    type="button"
                    className="btn-ghost"
                    style={{ height: 24, fontSize: 11.5, gap: 5 }}
                    onClick={() => void refresh()}
                  >
                    <RefreshCw size={11} />
                    Refresh
                  </button>
                </div>

                {status.devices.length === 0 ? (
                  <div
                    style={{
                      background: "var(--bg-surface)",
                      borderRadius: "var(--radius-sm)",
                      padding: "14px 12px",
                      fontSize: 12.5,
                      color: "var(--text-3)",
                      textAlign: "center",
                    }}
                  >
                    No devices paired yet. Click <strong>Pair a Device</strong> above to
                    generate a one-time link.
                  </div>
                ) : (
                  status.devices.map((dev) => (
                    <div
                      key={dev.endpoint_id}
                      style={{
                        background: "var(--bg-surface)",
                        borderRadius: "var(--radius-sm)",
                        padding: "10px 12px",
                        display: "flex",
                        alignItems: "center",
                        gap: 10,
                      }}
                    >
                      <Smartphone size={16} color="var(--text-2)" />
                      <div style={{ flex: 1, minWidth: 0 }}>
                        <div style={{ fontSize: 13, fontWeight: 600 }}>{dev.name}</div>
                        <div
                          className="mono"
                          style={{ fontSize: 11, color: "var(--text-3)" }}
                        >
                          {shortId(dev.endpoint_id)} · last seen{" "}
                          {formatRelativeTime(dev.last_seen_at)}
                        </div>
                      </div>
                      <button
                        type="button"
                        className="btn-ghost"
                        style={{
                          height: 28,
                          fontSize: 11.5,
                          color: "var(--red-text)",
                          gap: 5,
                        }}
                        disabled={busy !== null}
                        onClick={() => void handleRevoke(dev)}
                      >
                        {busy === `revoke:${dev.endpoint_id}` ? (
                          <Loader2 size={12} className="spin" />
                        ) : (
                          <Trash2 size={12} />
                        )}
                        Revoke
                      </button>
                    </div>
                  ))
                )}
              </div>
            </>
          )}
        </>
      )}
    </div>
  );
};
