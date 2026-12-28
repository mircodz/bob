import { useEffect, useState } from "react";
import { Button } from "@bob/ui/components/Button";
import { api, type BrowserRequest } from "../api/tauri";

// The local host may also be serving remote clients. Only a click in this
// desktop window may turn a tool request into a navigation.
let activation = Promise.resolve();

export function BrowserRequestBanner({ sessionId, onOpen }: {
  sessionId: string;
  onOpen: (url: string) => void;
}) {
  const [pending, setPending] = useState<BrowserRequest | null>(null);
  useEffect(() => {
    const generation = crypto.randomUUID?.() ?? Array.from(
      crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")
    ).join("");
    const seen = new Set<string>();
    let disposed = false;
    let unlisten: (() => void) | undefined;
    activation = activation.then(async () => {
      if (disposed) return;
      unlisten = await api.onOpenBrowser(request => {
        if (disposed || request.sessionId !== sessionId || request.generation !== generation ||
            !request.operationId || seen.has(request.operationId)) return;
        seen.add(request.operationId);
        setPending(request);
      });
      if (!disposed) await api.setBrowserActive(sessionId, generation, true);
    }).catch(error => console.warn("Could not enable sidebar preview requests", error));
    return () => {
      disposed = true;
      activation = activation.then(async () => {
        unlisten?.();
        await api.setBrowserActive(sessionId, generation, false);
      }).catch(error => console.warn("Could not disable sidebar preview requests", error));
    };
  }, [sessionId]);

  if (!pending || pending.sessionId !== sessionId) return null;
  return (
    <div className="banner-strip" role="group" aria-label="Local preview request" key={pending.operationId}>
      <span style={{ flex: 1, overflowWrap: "anywhere", maxHeight: 80, overflowY: "auto" }}>
        Preview <bdi>{pending.url}</bdi> in the sidebar?
      </span>
      <Button compact variant="ghost" onClick={() => setPending(null)}>Dismiss</Button>
      <Button compact variant="primary" onClick={() => {
        setPending(null);
        onOpen(pending.url);
      }}>Open preview</Button>
    </div>
  );
}
