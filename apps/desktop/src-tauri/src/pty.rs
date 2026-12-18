use anyhow::{anyhow, Context, Result};
use portable_pty::{native_pty_system, Child, ChildKiller, CommandBuilder, MasterPty, PtySize};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};

#[derive(Clone, Debug, Serialize)]
pub struct PtySpawnDto {
    pub id: String,
    pub shell: String,
}

#[derive(Clone, Debug, Serialize)]
struct PtyOutputEvent {
    id: String,
    data_base64: String,
}

#[derive(Clone, Debug, Serialize)]
struct PtyExitEvent {
    id: String,
    code: Option<u32>,
}

struct PtyHandle {
    master: Arc<Mutex<Box<dyn MasterPty + Send>>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    killer: Arc<Mutex<Box<dyn ChildKiller + Send + Sync>>>,
    child: Arc<Mutex<Box<dyn Child + Send + Sync>>>,
}

pub struct PtyManager {
    sessions: Arc<Mutex<HashMap<String, PtyHandle>>>,
}

fn terminate_handle(handle: PtyHandle) {
    let PtyHandle {
        master,
        writer,
        killer,
        child,
    } = handle;
    drop(writer);
    drop(master);
    if let Ok(mut k) = killer.lock() {
        let _ = k.kill();
    }
    let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl PtyManager {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn spawn(
        &self,
        app: AppHandle,
        id: String,
        workspace: &str,
        cols: u16,
        rows: u16,
    ) -> Result<PtySpawnDto> {
        let pty_system = native_pty_system();
        let size = PtySize {
            rows: rows.max(4),
            cols: cols.max(10),
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = pty_system
            .openpty(size)
            .map_err(|e| anyhow!("open pty: {e}"))?;

        let (shell_path, shell_name, args) = default_shell();
        let mut cmd = CommandBuilder::new(&shell_path);
        for arg in args {
            cmd.arg(arg);
        }
        let cwd = Path::new(workspace);
        if cwd.is_dir() {
            cmd.cwd(cwd);
        } else if let Some(home) = dirs::home_dir() {
            cmd.cwd(home);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "bob");

        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| anyhow!("spawn shell {shell_path}: {e}"))?;
        drop(pair.slave);

        let mut reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(e) => {
                drop(pair.master);
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!("clone pty reader: {e}"));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(e) => {
                drop(reader);
                drop(pair.master);
                let _ = child.kill();
                let _ = child.wait();
                return Err(anyhow!("take pty writer: {e}"));
            }
        };

        let id = if id.trim().is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            id
        };
        let killer = Arc::new(Mutex::new(child.clone_killer()));
        let child = Arc::new(Mutex::new(child));
        let handle = PtyHandle {
            master: Arc::new(Mutex::new(pair.master)),
            writer: Arc::new(Mutex::new(writer)),
            killer,
            child: Arc::clone(&child),
        };

        let replaced = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.insert(id.clone(), handle)
        };
        if let Some(old) = replaced {
            terminate_handle(old);
        }

        let id_for_thread = id.clone();
        let child_for_thread = Arc::clone(&child);
        let sessions_for_thread = Arc::clone(&self.sessions);
        let short_id: String = id.chars().take(8).collect();

        if let Err(err) = std::thread::Builder::new()
            .name(format!("bob-pty-{short_id}"))
            .spawn(move || {
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let encoded = bob::kernel::base64_encode(&buf[..n]);
                            let _ = app.emit(
                                "bob:pty-output",
                                PtyOutputEvent {
                                    id: id_for_thread.clone(),
                                    data_base64: encoded,
                                },
                            );
                        }
                        Err(_) => break,
                    }
                }
                drop(reader);
                let code = {
                    let mut child = child_for_thread.lock().unwrap_or_else(|e| e.into_inner());
                    child.wait().ok().map(|status| status.exit_code())
                };
                let was_current = {
                    let mut map = sessions_for_thread
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if map
                        .get(&id_for_thread)
                        .is_some_and(|h| Arc::ptr_eq(&h.child, &child_for_thread))
                    {
                        map.remove(&id_for_thread);
                        true
                    } else {
                        false
                    }
                };
                if was_current {
                    let _ = app.emit(
                        "bob:pty-exit",
                        PtyExitEvent {
                            id: id_for_thread,
                            code,
                        },
                    );
                }
            })
        {
            let removed = {
                let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
                map.remove(&id)
            };
            if let Some(handle) = removed {
                terminate_handle(handle);
            }
            return Err(err).context("spawn pty reader thread");
        }

        Ok(PtySpawnDto {
            id,
            shell: shell_name,
        })
    }

    pub fn write(&self, id: &str, data: &str) -> Result<()> {
        let writer = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(id).map(|h| Arc::clone(&h.writer))
        }
        .ok_or_else(|| anyhow!("terminal session not found"))?;
        let mut writer = writer.lock().unwrap_or_else(|e| e.into_inner());
        writer.write_all(data.as_bytes()).context("write to pty")?;
        writer.flush().context("flush pty")?;
        Ok(())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> Result<()> {
        let master = {
            let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.get(id).map(|h| Arc::clone(&h.master))
        };
        if let Some(master) = master {
            let master = master.lock().unwrap_or_else(|e| e.into_inner());
            master
                .resize(PtySize {
                    rows: rows.max(4),
                    cols: cols.max(10),
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| anyhow!("resize pty: {e}"))?;
        }
        Ok(())
    }

    pub fn kill(&self, id: &str) {
        let removed = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(id)
        };
        if let Some(handle) = removed {
            terminate_handle(handle);
        }
    }

    pub fn kill_all(&self) {
        let drained: Vec<PtyHandle> = {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().map(|(_, s)| s).collect()
        };
        let mut children = Vec::with_capacity(drained.len());
        for handle in drained {
            let PtyHandle {
                master,
                writer,
                killer,
                child,
            } = handle;
            drop(writer);
            drop(master);
            if let Ok(mut k) = killer.lock() {
                let _ = k.kill();
            }
            children.push(child);
        }
        for child in children {
            let mut child = child.lock().unwrap_or_else(|e| e.into_inner());
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn default_shell() -> (String, String, Vec<&'static str>) {
    #[cfg(windows)]
    {
        if let Ok(comspec) = std::env::var("COMSPEC") {
            let name = Path::new(&comspec)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("cmd.exe")
                .to_owned();
            return (comspec, name, Vec::new());
        }
        ("powershell.exe".into(), "powershell".into(), Vec::new())
    }
    #[cfg(not(windows))]
    {
        let shell = std::env::var("SHELL")
            .ok()
            .filter(|s| !s.trim().is_empty() && Path::new(s).exists())
            .unwrap_or_else(|| {
                if Path::new("/bin/zsh").exists() {
                    "/bin/zsh".into()
                } else {
                    "/bin/bash".into()
                }
            });
        let name = Path::new(&shell)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sh")
            .to_owned();
        (shell, name, vec!["-l"])
    }
}
