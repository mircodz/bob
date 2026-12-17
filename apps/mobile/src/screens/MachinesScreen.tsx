import React, { useEffect, useState } from "react";
import {
  Camera,
  ClipboardPaste,
  Laptop,
  Loader2,
  Moon,
  Plus,
  Sun,
  Trash2,
  Wifi,
} from "lucide-react";
import {
  Format,
  checkPermissions,
  openAppSettings,
  requestPermissions,
  scan,
} from "@tauri-apps/plugin-barcode-scanner";
import { formatRelativeTime } from "@bob/ui/utils/format";
import {
  remoteApi,
  type ConnectionStateEvent,
  type DeviceInfoDto,
  type PairedMachine,
} from "../api/remote";

interface MachinesScreenProps {
  machines: PairedMachine[];
  connection: ConnectionStateEvent;
  theme: "dark" | "light";
  onToggleTheme: () => void;
  onPaired: (status: ConnectionStateEvent) => void;
  onConnect: (endpointId: string) => Promise<void>;
  onRemove: (endpointId: string) => Promise<void>;
}

function shortId(id: string): string {
  return id.length > 14 ? `${id.slice(0, 8)}…${id.slice(-4)}` : id;
}

export const MachinesScreen: React.FC<MachinesScreenProps> = ({
  machines,
  connection,
  theme,
  onToggleTheme,
  onPaired,
  onConnect,
  onRemove,
}) => {
  const [deviceInfo, setDeviceInfo] = useState<DeviceInfoDto | null>(null);
  const [ticketUri, setTicketUri] = useState("");
  const [deviceName, setDeviceName] = useState("");
  const [pairing, setPairing] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [connectingId, setConnectingId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showPairForm, setShowPairForm] = useState(machines.length === 0);

  useEffect(() => {
    remoteApi
      .mobileDeviceInfo()
      .then((info) => {
        setDeviceInfo(info);
        setDeviceName((prev) => prev || info.default_device_name);
      })
      .catch(() => {});
  }, []);

  useEffect(() => {
    if (machines.length === 0) {
      setShowPairForm(true);
    }
  }, [machines.length]);

  const pairWithTicket = async (rawTicket: string) => {
    const cleaned = rawTicket.trim();
    if (!cleaned) {
      setError("Scan a pairing QR code or paste a bobpair://v2 link.");
      return;
    }
    setPairing(true);
    setError(null);
    try {
      const status = await remoteApi.pairMachine(cleaned, deviceName.trim() || null);
      setTicketUri("");
      setShowPairForm(false);
      onPaired(status);
    } catch (err) {
      setError(String(err));
    } finally {
      setPairing(false);
    }
  };

  const handleScanQr = async () => {
    if (scanning || pairing) return;
    setError(null);
    setScanning(true);
    try {
      let perm = await checkPermissions();
      if (perm !== "granted") {
        perm = await requestPermissions();
      }
      if (perm !== "granted") {
        setError(
          "Camera permission is required to scan QR codes. Enable Camera access in iPhone Settings."
        );
        try {
          await openAppSettings();
        } catch {}
        return;
      }
      const result = await scan({
        windowed: false,
        formats: [Format.QRCode],
        cameraDirection: "back",
      });
      const content = result?.content?.trim();
      if (content) {
        setTicketUri(content);
        await pairWithTicket(content);
      }
    } catch (err) {
      const msg = String(err);
      if (msg.toLowerCase().includes("cancel")) {
        return;
      }
      if (msg.includes("plugin:barcode-scanner") || msg.includes("not found")) {
        setError("Camera QR scanning is available on iPhone/Android; paste a bobpair://v2 link here.");
      } else {
        setError(msg);
      }
    } finally {
      setScanning(false);
    }
  };

  const handlePaste = async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text) {
        setTicketUri(text.trim());
        setError(null);
      }
    } catch {
      setError("Clipboard access was blocked; paste the bobpair://v2 link manually.");
    }
  };

  const handlePair = async (e: React.FormEvent) => {
    e.preventDefault();
    await pairWithTicket(ticketUri);
  };

  const handleConnect = async (endpointId: string) => {
    setConnectingId(endpointId);
    setError(null);
    try {
      await onConnect(endpointId);
    } catch (err) {
      setError(String(err));
    } finally {
      setConnectingId(null);
    }
  };

  const handleRemove = async (endpointId: string) => {
    setError(null);
    try {
      await onRemove(endpointId);
    } catch (err) {
      setError(String(err));
    }
  };

  const activeError = error || connection.error;

  return (
    <div className="mobile-root">
      <header className="mobile-topbar">
        <div className="mobile-topbar-title">
          <span className="mobile-topbar-heading">bob Remote</span>
          <span className="mobile-topbar-sub">
            {machines.length === 0
              ? "Pair once, control anywhere"
              : `${machines.length} paired ${machines.length === 1 ? "computer" : "computers"}`}
          </span>
        </div>
        {machines.length > 0 && (
          <button
            type="button"
            className="mobile-icon-btn"
            onClick={() => setShowPairForm((v) => !v)}
            title="Pair another computer"
          >
            <Plus size={19} />
          </button>
        )}
        <button
          type="button"
          className="mobile-icon-btn"
          onClick={onToggleTheme}
          title="Toggle theme"
        >
          {theme === "dark" ? <Sun size={18} /> : <Moon size={18} />}
        </button>
      </header>

      <div className="mobile-scroll">
        {activeError && <div className="mobile-banner error">{activeError}</div>}

        {machines.length > 0 && (
          <>
            <div className="mobile-section-label">Paired Computers</div>
            {machines.map((m) => {
              const isConnected =
                connection.state === "connected" &&
                connection.machine?.endpoint_id === m.endpoint_id;
              const isBusy =
                connectingId === m.endpoint_id ||
                (connection.state === "connecting" &&
                  connection.machine?.endpoint_id === m.endpoint_id);
              return (
                <div key={m.endpoint_id} className="machine-row">
                  <button
                    type="button"
                    className="machine-row-main"
                    disabled={isBusy}
                    onClick={() => handleConnect(m.endpoint_id)}
                  >
                    <div className="machine-icon-box">
                      {isBusy ? (
                        <Loader2 size={18} className="spin" />
                      ) : (
                        <Laptop size={18} />
                      )}
                    </div>
                    <div className="machine-meta">
                      <span className="machine-name">{m.name}</span>
                      <span className="machine-sub">
                        {isConnected
                          ? "Connected · Tap to open"
                          : `${shortId(m.endpoint_id)} · ${formatRelativeTime(m.last_connected_at)}`}
                      </span>
                    </div>
                    <span
                      className={`conn-dot ${
                        isConnected
                          ? "connected"
                          : isBusy
                            ? "connecting"
                            : "disconnected"
                      }`}
                    />
                  </button>
                  <button
                    type="button"
                    className="mobile-icon-btn"
                    title="Forget computer"
                    onClick={() => void handleRemove(m.endpoint_id)}
                  >
                    <Trash2 size={16} />
                  </button>
                </div>
              );
            })}
          </>
        )}

        {showPairForm && (
          <form className="mobile-card" onSubmit={handlePair}>
            <div
              style={{
                display: "flex",
                alignItems: "center",
                gap: 8,
                fontWeight: 650,
                fontSize: 15,
              }}
            >
              <Wifi size={17} color="var(--accent)" />
              <span>Pair a computer</span>
            </div>
            <div className="mobile-code-hint">
              On your computer, open <strong>Settings → Remote Control</strong> in bob Desktop
              (or run <strong>bob pair</strong>) and scan the QR code.
            </div>

            <button
              type="button"
              className="mobile-btn primary"
              style={{ height: 46, fontSize: 15 }}
              disabled={scanning || pairing}
              onClick={handleScanQr}
            >
              {scanning ? (
                <>
                  <Loader2 size={17} className="spin" />
                  Opening camera…
                </>
              ) : (
                <>
                  <Camera size={18} />
                  Scan QR Code
                </>
              )}
            </button>

            <input
              type="text"
              className="mobile-input"
              placeholder="This device's name (e.g. iPhone)"
              value={deviceName}
              onChange={(e) => setDeviceName(e.target.value)}
            />

            <textarea
              className="mobile-textarea"
              placeholder="Or paste bobpair://v2?id=..."
              value={ticketUri}
              onChange={(e) => setTicketUri(e.target.value)}
              spellCheck={false}
              autoCapitalize="none"
              autoCorrect="off"
            />

            <div className="mobile-btn-row">
              <button
                type="button"
                className="mobile-btn subtle"
                onClick={handlePaste}
                disabled={pairing || scanning}
              >
                <ClipboardPaste size={15} />
                Paste
              </button>
              <button
                type="submit"
                className="mobile-btn subtle"
                style={{ flex: 1 }}
                disabled={pairing || scanning || !ticketUri.trim()}
              >
                {pairing ? (
                  <>
                    <Loader2 size={16} className="spin" />
                    Pairing…
                  </>
                ) : (
                  "Pair with Link"
                )}
              </button>
            </div>
          </form>
        )}

        {deviceInfo && (
          <div
            style={{
              textAlign: "center",
              fontSize: 11,
              fontFamily: "var(--font-mono)",
              color: "var(--text-3)",
              marginTop: "auto",
              paddingTop: 12,
            }}
          >
            Device ID: {shortId(deviceInfo.endpoint_id)}
          </div>
        )}
      </div>
    </div>
  );
};
