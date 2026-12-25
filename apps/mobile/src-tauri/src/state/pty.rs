use super::{MobileState, CONNECT_TIMEOUT};
use anyhow::{anyhow, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use bob_p2p::RemotePtyHandle;
use bob_rpc::{PtyServerFrame, MAX_PTY_CHUNK_BYTES};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

struct Terminal {
    token: Uuid,
    _cancel: oneshot::Sender<()>,
    handle: Option<Arc<RemotePtyHandle>>,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // A blocked write may still own a handle when the connection goes away.
        if let Some(handle) = &self.handle {
            handle.abort();
        }
    }
}

#[derive(Default)]
pub(super) struct Terminals {
    slots: HashMap<String, Terminal>,
}

impl Terminals {
    fn reserve(&mut self, id: &str) -> Result<(Uuid, oneshot::Receiver<()>)> {
        ensure!(!id.trim().is_empty(), "Missing terminal ID");
        ensure!(!self.slots.contains_key(id), "Terminal already open");
        // The daemon's PTY table is shared by all clients. Never reuse a UI ID on the wire.
        let token = Uuid::new_v4();
        let (cancel, cancelled) = oneshot::channel();
        self.slots.insert(
            id.to_owned(),
            Terminal {
                token,
                _cancel: cancel,
                handle: None,
            },
        );
        Ok((token, cancelled))
    }

    fn current(&mut self, id: &str, token: Uuid) -> Result<&mut Terminal> {
        self.slots
            .get_mut(id)
            .filter(|slot| slot.token == token)
            .ok_or_else(|| anyhow!("Terminal closed"))
    }

    pub(super) fn drain_exits(&mut self) -> impl Iterator<Item = Value> + '_ {
        self.slots
            .drain()
            .map(|(id, _)| json!({ "id": id, "code": null }))
    }

    fn exit(&mut self, app: &AppHandle, id: &str, code: Option<u32>) {
        self.slots.remove(id);
        let _ = app.emit("bob:pty-exit", json!({ "id": id, "code": code }));
    }
}

impl MobileState {
    pub async fn pty_spawn(
        &self,
        app: AppHandle,
        host_id: Option<String>,
        id: String,
        workspace: String,
        cols: u16,
        rows: u16,
    ) -> Result<Value> {
        ensure!(!workspace.trim().is_empty(), "Missing terminal workspace");
        ensure!(cols > 0 && rows > 0, "Invalid terminal size");
        let (session, (token, cancelled)) = {
            let mut guard = self.active.lock().await;
            let conn = guard.connected(host_id.as_deref())?;
            (Arc::clone(&conn.session), conn.ptys.reserve(&id)?)
        };
        let open = session.open_pty(token.to_string(), workspace, cols, rows);
        let result = tokio::select! {
            _ = cancelled => return Err(anyhow!("Terminal closed")),
            result = timeout(CONNECT_TIMEOUT, open) => result.context("Timed out opening remote terminal").and_then(|r| r),
        };
        let mut guard = self.active.lock().await;
        let ptys = &mut guard.connected(None)?.ptys;
        let slot = ptys.current(&id, token)?;
        let (handle, mut frames) = match result {
            Ok(opened) => opened,
            Err(err) => {
                ptys.slots.remove(&id);
                return Err(err);
            }
        };
        let dto = json!({ "id": id, "shell": handle.shell });
        slot.handle = Some(Arc::new(handle));

        let active = Arc::clone(&self.active);
        tokio::spawn(async move {
            loop {
                let frame = frames.recv().await.unwrap_or(PtyServerFrame::Exit(None));
                let mut guard = active.lock().await;
                let Ok(conn) = guard.connected(None) else {
                    break;
                };
                let ptys = &mut conn.ptys;
                if ptys.current(&id, token).is_err() {
                    break;
                }
                match frame {
                    PtyServerFrame::Data(bytes) => {
                        let event = json!({ "id": id, "data_base64": STANDARD.encode(bytes) });
                        if app.emit("bob:pty-output", event).is_err() {
                            ptys.exit(&app, &id, None);
                            break;
                        }
                    }
                    PtyServerFrame::Exit(code) => {
                        ptys.exit(&app, &id, code);
                        break;
                    }
                }
            }
        });
        Ok(dto)
    }

    async fn send_pty(
        &self,
        app: &AppHandle,
        id: &str,
        send: impl AsyncFnOnce(&RemotePtyHandle) -> Result<()>,
    ) -> Result<()> {
        let (token, handle) = {
            let mut guard = self.active.lock().await;
            let slot = guard
                .connected(None)?
                .ptys
                .slots
                .get(id)
                .ok_or_else(|| anyhow!("Terminal closed"))?;
            (
                slot.token,
                slot.handle
                    .clone()
                    .ok_or_else(|| anyhow!("Terminal not ready"))?,
            )
        };
        let result = timeout(CONNECT_TIMEOUT, send(&handle))
            .await
            .context("Remote terminal timed out")
            .and_then(|r| r);
        let mut guard = self.active.lock().await;
        let ptys = &mut guard.connected(None)?.ptys;
        ptys.current(id, token)?;
        result.inspect_err(|_| ptys.exit(app, id, None))
    }

    pub async fn pty_write(&self, app: &AppHandle, id: &str, data: String) -> Result<()> {
        ensure!(
            data.len() <= MAX_PTY_CHUNK_BYTES,
            "Terminal input too large"
        );
        self.send_pty(app, id, async |pty| pty.write(data.into_bytes()).await)
            .await
    }

    pub async fn pty_resize(&self, app: &AppHandle, id: &str, cols: u16, rows: u16) -> Result<()> {
        ensure!(cols > 0 && rows > 0, "Invalid terminal size");
        self.send_pty(app, id, async |pty| pty.resize(cols, rows).await)
            .await
    }

    pub async fn pty_kill(&self, id: &str) -> Result<()> {
        let slot = self
            .active
            .lock()
            .await
            .current
            .as_mut()
            .and_then(|conn| conn.ptys.slots.remove(id));
        if let Some(handle) = slot.as_ref().and_then(|slot| slot.handle.as_ref()) {
            timeout(CONNECT_TIMEOUT, handle.kill())
                .await
                .context("Remote terminal timed out")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn kill_during_open_cancels_and_stale_frames_cannot_target_reused_id() {
        let mut ptys = Terminals::default();
        let (first, cancelled) = ptys.reserve("tab").unwrap();
        assert!(ptys.reserve("tab").is_err());
        ptys.slots.remove("tab");
        assert!(cancelled.await.is_err());
        let (second, _) = ptys.reserve("tab").unwrap();
        assert!(ptys.current("tab", first).is_err());
        assert!(ptys.current("tab", second).is_ok());
    }

    #[tokio::test]
    async fn disconnected_requests_do_not_fall_back_to_the_device() {
        let state = MobileState::new(Default::default());
        let request = bob_rpc::RpcRequest::ListWorkspaceDir {
            workspace: ".".into(),
            rel_path: None,
        };
        assert!(state.rpc_on(None, request).await.is_err());
        assert!(state.active.lock().await.connected(None).is_err());
        state.pty_kill("already-closed").await.unwrap();
    }

    #[tokio::test]
    async fn teardown_cancels_and_reports_each_remaining_terminal_once() {
        let mut ptys = Terminals::default();
        let (_, a) = ptys.reserve("one").unwrap();
        let (_, b) = ptys.reserve("two").unwrap();
        let _ = ptys.reserve("closed").unwrap();
        ptys.slots.remove("closed");
        let exits: Vec<_> = ptys.drain_exits().collect();
        assert_eq!(exits.len(), 2);
        assert!(exits.contains(&json!({"id": "one", "code": null})));
        assert!(exits.contains(&json!({"id": "two", "code": null})));
        assert!(ptys.drain_exits().next().is_none());
        assert!(a.await.is_err());
        assert!(b.await.is_err());
    }
}
