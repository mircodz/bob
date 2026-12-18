import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "../api/tauri";
import type { VoiceInstallProgressDto, VoiceStatusDto } from "../types/bob";

export type VoiceUiState = "idle" | "loading" | "listening" | "transcribing";

interface UseVoiceDictationParams {
  sessionWorkspace: string | undefined;
  defaultWorkspace: string | undefined;
  onInsertSpokenText: (text: string) => void;
  onOpenVoiceSettings: () => void;
  onError: (msg: string | null) => void;
}

export function useVoiceDictation({
  sessionWorkspace,
  defaultWorkspace,
  onInsertSpokenText,
  onOpenVoiceSettings,
  onError,
}: UseVoiceDictationParams) {
  const [voiceStatus, setVoiceStatus] = useState<VoiceStatusDto | null>(null);
  const [voiceState, setVoiceState] = useState<VoiceUiState>("idle");
  const [voiceLevel, setVoiceLevel] = useState(0);
  const [voiceInstallProgress, setVoiceInstallProgress] =
    useState<VoiceInstallProgressDto | null>(null);

  const sessionWorkspaceRef = useRef<string | undefined>(sessionWorkspace);
  sessionWorkspaceRef.current = sessionWorkspace;
  const callbacksRef = useRef({
    onInsertSpokenText,
    onOpenVoiceSettings,
    onError,
  });
  callbacksRef.current = {
    onInsertSpokenText,
    onOpenVoiceSettings,
    onError,
  };

  useEffect(() => {
    let disposed = false;
    let unlistenVoice: (() => void) | null = null;
    let unlistenVoiceInstall: (() => void) | null = null;

    api
      .onVoiceEvent((ev) => {
        if (disposed) return;
        switch (ev.kind) {
          case "loading":
            setVoiceState("loading");
            setVoiceLevel(0);
            break;
          case "listening":
            setVoiceState("listening");
            break;
          case "level":
            setVoiceLevel(ev.rms);
            break;
          case "transcribing":
            setVoiceState("transcribing");
            setVoiceLevel(0);
            break;
          case "idle":
            setVoiceState("idle");
            setVoiceLevel(0);
            break;
          case "text":
            callbacksRef.current.onInsertSpokenText(ev.text);
            break;
          case "error":
            setVoiceState("idle");
            setVoiceLevel(0);
            callbacksRef.current.onError(ev.message);
            break;
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenVoice = fn;
      });

    api
      .onVoiceInstallProgress((progress) => {
        if (disposed) return;
        setVoiceInstallProgress(progress);
        if (progress.phase === "done") {
          void api
            .voiceStatus(sessionWorkspaceRef.current)
            .then(setVoiceStatus)
            .catch(() => {});
        }
      })
      .then((fn) => {
        if (disposed) fn();
        else unlistenVoiceInstall = fn;
      });

    return () => {
      disposed = true;
      unlistenVoice?.();
      unlistenVoiceInstall?.();
    };
  }, []);

  // Refresh local Whisper voice status when workspace changes
  useEffect(() => {
    let alive = true;
    api
      .voiceStatus(sessionWorkspace ?? defaultWorkspace)
      .then((st) => {
        if (alive) setVoiceStatus(st);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [sessionWorkspace, defaultWorkspace]);

  const handleToggleVoice = useCallback(async () => {
    if (voiceState === "listening") {
      try {
        await api.voiceStop();
      } catch (e) {
        callbacksRef.current.onError(String(e));
      }
      return;
    }
    if (voiceState === "loading" || voiceState === "transcribing") {
      return;
    }
    const ws = sessionWorkspaceRef.current ?? defaultWorkspace;
    let st = voiceStatus;
    if (!st) {
      try {
        st = await api.voiceStatus(ws);
        setVoiceStatus(st);
      } catch (e) {
        callbacksRef.current.onError(String(e));
        return;
      }
    }
    if (!st.supported || !st.active_model) {
      callbacksRef.current.onOpenVoiceSettings();
      return;
    }
    try {
      callbacksRef.current.onError(null);
      await api.voiceStart(ws);
    } catch (e) {
      const msg = String(e);
      if (msg.toLowerCase().includes("no voice model")) {
        callbacksRef.current.onOpenVoiceSettings();
      } else {
        callbacksRef.current.onError(msg);
      }
    }
  }, [defaultWorkspace, voiceState, voiceStatus]);

  const handleCancelVoice = useCallback(async () => {
    try {
      await api.voiceCancel();
    } catch {
      // ignore
    }
    setVoiceState("idle");
    setVoiceLevel(0);
  }, []);

  return {
    voiceStatus,
    setVoiceStatus,
    voiceState,
    voiceLevel,
    voiceInstallProgress,
    handleToggleVoice,
    handleCancelVoice,
  };
}
