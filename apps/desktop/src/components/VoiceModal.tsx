import React, { useState } from "react";
import { Check, Download, Loader2, Mic, X } from "lucide-react";
import { api } from "../api/tauri";
import type { VoiceInstallProgressDto, VoiceStatusDto } from "../types/bob";
import { formatBytes } from "../utils/format";

interface VoiceModalProps {
  status: VoiceStatusDto | null;
  progress: VoiceInstallProgressDto | null;
  workspace?: string | null;
  onStatusChange: (status: VoiceStatusDto) => void;
  onClose?: () => void;
  embedded?: boolean;
}

export const VoiceModal: React.FC<VoiceModalProps> = ({
  status,
  progress,
  workspace,
  onStatusChange,
  onClose,
  embedded = false,
}) => {
  const [busyModel, setBusyModel] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const installing =
    status?.installing_model ??
    (progress && (progress.phase === "downloading" || progress.phase === "verifying")
      ? progress.model
      : null);

  const handleInstall = async (model: string) => {
    if (installing || busyModel) return;
    setError(null);
    setBusyModel(model);
    try {
      const updated = await api.voiceInstallModel(model, workspace);
      onStatusChange(updated);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyModel(null);
    }
  };

  const handleSelect = async (model: string) => {
    if (installing || busyModel) return;
    setError(null);
    setBusyModel(model);
    try {
      const updated = await api.voiceSetModel(model, workspace);
      onStatusChange(updated);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyModel(null);
    }
  };

  const pct =
    progress && progress.total_bytes > 0
      ? Math.min(100, Math.round((progress.done_bytes / progress.total_bytes) * 100))
      : 0;

  const content = (
    <div className={embedded ? "settings-panel-stack" : "modal-card"} style={embedded ? undefined : { maxWidth: 520 }} onClick={embedded ? undefined : (e) => e.stopPropagation()}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
        <h2 className="modal-title" style={{ display: "flex", alignItems: "center", gap: 8 }}>
          <Mic size={15} color="var(--accent)" />
          Local Voice Dictation
        </h2>
        {!embedded && onClose && (
          <button
            type="button"
            className="btn-ghost"
            style={{ width: 26, height: 26, padding: 0 }}
            onClick={onClose}
          >
            <X size={15} />
          </button>
        )}
      </div>

        <p style={{ margin: 0, fontSize: 12.5, color: "var(--text-2)", lineHeight: 1.5 }}>
          Speech is transcribed locally with Whisper on your device — audio never leaves your
          machine. Press <kbd className="kbd-chip">Ctrl+R</kbd> or click the mic button to
          start/stop dictation, and <kbd className="kbd-chip">Esc</kbd> to cancel.
        </p>

        {!status?.supported ? (
          <div className="banner-strip" style={{ borderRadius: "var(--radius-sm)" }}>
            Local voice dictation is supported on macOS and Windows.
          </div>
        ) : (
          <div className="voice-model-list">
            {status.available_models.map((m) => {
              const isActive = status.active_model === m.name;
              const isDownloadingThis = installing === m.name || busyModel === m.name;
              return (
                <div
                  key={m.name}
                  className={`voice-model-card ${isActive ? "active" : ""}`}
                >
                  <div className="voice-model-top">
                    <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
                        <span className="mono" style={{ fontWeight: 600, fontSize: 13 }}>
                          {m.name}
                        </span>
                        {isActive && <span className="badge badge-accent">Active</span>}
                        {m.installed && !isActive && (
                          <span className="badge badge-neutral">Installed</span>
                        )}
                      </div>
                      <span style={{ fontSize: 11.8, color: "var(--text-3)" }}>
                        {m.summary}
                      </span>
                    </div>

                    {m.installed ? (
                      <button
                        type="button"
                        className={isActive ? "btn-secondary" : "btn-primary"}
                        style={{ height: 28, fontSize: 12 }}
                        disabled={isActive || Boolean(installing) || Boolean(busyModel)}
                        onClick={() => void handleSelect(m.name)}
                      >
                        {isActive ? (
                          <>
                            <Check size={12} />
                            Selected
                          </>
                        ) : (
                          "Use model"
                        )}
                      </button>
                    ) : (
                      <button
                        type="button"
                        className="btn-primary"
                        style={{ height: 28, fontSize: 12 }}
                        disabled={Boolean(installing) || Boolean(busyModel)}
                        onClick={() => void handleInstall(m.name)}
                      >
                        {isDownloadingThis ? (
                          <>
                            <Loader2 size={12} className="spin" />
                            {progress?.phase === "verifying" ? "Verifying…" : `${pct}%`}
                          </>
                        ) : (
                          <>
                            <Download size={12} />
                            Download
                          </>
                        )}
                      </button>
                    )}
                  </div>

                  {isDownloadingThis && progress && (
                    <div className="voice-progress-wrap">
                      <div className="voice-progress-track">
                        <div
                          className="voice-progress-fill"
                          style={{
                            width: `${progress.phase === "verifying" ? 100 : pct}%`,
                          }}
                        />
                      </div>
                      <div className="voice-progress-meta mono">
                        {progress.phase === "verifying"
                          ? "Verifying SHA-256 checksum…"
                          : `${formatBytes(progress.done_bytes)} / ${formatBytes(progress.total_bytes)} (${pct}%)`}
                      </div>
                    </div>
                  )}
                </div>
              );
            })}

            {status.installed_models.length > 1 && (
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", paddingTop: 4 }}>
                <span style={{ fontSize: 12, color: "var(--text-3)" }}>
                  Auto mode prefers <span className="mono">large-v3-turbo</span> when installed.
                </span>
                <button
                  type="button"
                  className="btn-ghost"
                  style={{ height: 26, fontSize: 11.5 }}
                  disabled={
                    (!status.configured_model || status.configured_model === "auto") ||
                    Boolean(installing) ||
                    Boolean(busyModel)
                  }
                  onClick={() => void handleSelect("auto")}
                >
                  Reset to Auto
                </button>
              </div>
            )}
          </div>
        )}

        {(error || progress?.phase === "error") && (
          <div style={{ color: "var(--red-text)", fontSize: 12.2 }}>
            {error || progress?.message}
          </div>
        )}

        {!embedded && onClose && (
          <div style={{ display: "flex", justifyContent: "flex-end" }}>
            <button type="button" className="btn-secondary" onClick={onClose}>
              Done
            </button>
          </div>
        )}
      </div>
  );

  if (embedded) return content;
  return (
    <div className="modal-backdrop" onClick={onClose}>
      {content}
    </div>
  );
};
