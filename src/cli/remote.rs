use super::sessions;
use super::Args;
use anyhow::{bail, Context, Result};
use bob::host::dto::{BootstrapDto, OpenedSessionDto, SessionListDto};
use bob_p2p::{P2pClient, PairedMachine, PairedMachines, PairingTicket, RemotePaths};
use bob_rpc::{MachineInfo, RpcRequest};
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

fn short_id(id: &str) -> String {
    if id.len() <= 14 {
        id.to_owned()
    } else {
        format!("{}…{}", &id[..8], &id[id.len() - 4..])
    }
}

pub async fn pair_connect(ticket_url: &str, label: Option<String>, local_only: bool) -> Result<()> {
    let ticket = PairingTicket::from_url(ticket_url).context("parse pairing link")?;
    let device_name = label
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(bob::daemon::default_machine_name);
    let paths = RemotePaths::default_client_dir()?;

    eprintln!(
        "Pairing with {} ({})…",
        ticket.machine_name,
        short_id(&ticket.endpoint_id.to_string())
    );
    let client = P2pClient::bind(paths, !local_only).await?;
    let paired = tokio::time::timeout(CONNECT_TIMEOUT, client.pair(&ticket, &device_name))
        .await
        .context("timed out connecting to host for pairing")??;
    client.close().await;

    println!(
        "\x1b[32m✓\x1b[0m Paired with \x1b[1m{}\x1b[0m ({})",
        paired.name,
        short_id(&paired.endpoint_id)
    );
    println!("  connect:  bob --remote {}", paired.name);
    println!("  resume:   bob --remote {} --resume", paired.name);
    Ok(())
}

pub fn list_machines() -> Result<()> {
    let paths = RemotePaths::default_client_dir()?;
    let store = PairedMachines::load(&paths)?;
    if store.machines.is_empty() {
        println!("No paired remote machines.");
        println!("Run `bob pair` on a remote host, then pair from here with:");
        println!("  bob pair --connect \"bobpair://v2/...\"");
        return Ok(());
    }
    println!("Paired machines ({}):", store.machines.len());
    for m in &store.machines {
        let transport = if !m.direct_addrs.is_empty() && m.relay_url.is_some() {
            "direct + relay"
        } else if !m.direct_addrs.is_empty() {
            "direct"
        } else if m.relay_url.is_some() {
            "relay"
        } else {
            "auto"
        };
        println!(
            "  \x1b[1m{:<20}\x1b[0m {}  \x1b[90m{}\x1b[0m",
            m.name,
            short_id(&m.endpoint_id),
            transport
        );
    }
    Ok(())
}

pub fn remove_machine(query: &str) -> Result<()> {
    let paths = RemotePaths::default_client_dir()?;
    let mut store = PairedMachines::load(&paths)?;
    let target = store.find_by_query(query)?.clone();
    store.remove(&target.endpoint_id);
    store.save(&paths)?;
    println!(
        "Removed paired machine \x1b[1m{}\x1b[0m ({}).",
        target.name,
        short_id(&target.endpoint_id)
    );
    Ok(())
}

pub async fn ping_machines(query: Option<&str>, local_only: bool) -> Result<()> {
    let paths = RemotePaths::default_client_dir()?;
    let store = PairedMachines::load(&paths)?;
    if store.machines.is_empty() {
        println!("No paired remote machines.");
        return Ok(());
    }
    let targets: Vec<PairedMachine> = match query {
        Some(q) => vec![store.find_by_query(q)?.clone()],
        None => store.machines.clone(),
    };

    let client = P2pClient::bind(paths, !local_only).await?;
    for machine in &targets {
        print!("  {:<20} ", machine.name);
        let _ = std::io::stdout().flush();
        let started = Instant::now();
        let outcome = tokio::time::timeout(CONNECT_TIMEOUT, async {
            let sess = client.connect_machine(machine).await?;
            let info_val = sess.call(RpcRequest::GetMachineInfo).await?;
            let info: MachineInfo =
                serde_json::from_value(info_val).context("decode machine info")?;
            let _ = sess.call(RpcRequest::Ping).await?;
            sess.close();
            Ok::<MachineInfo, anyhow::Error>(info)
        })
        .await;
        match outcome {
            Ok(Ok(info)) => {
                let rtt = started.elapsed().as_millis();
                println!(
                    "\x1b[32m● online\x1b[0m  {}ms  {}  v{}  \x1b[90m{}\x1b[0m",
                    rtt,
                    info.os,
                    info.version,
                    short_id(&info.machine_id)
                );
            }
            Ok(Err(err)) => {
                println!("\x1b[31m○ offline\x1b[0m  \x1b[90m{err:#}\x1b[0m");
            }
            Err(_) => {
                println!("\x1b[31m○ timeout\x1b[0m  \x1b[90mdid not respond within 15s\x1b[0m");
            }
        }
    }
    client.close().await;
    Ok(())
}

pub async fn connect_and_open(
    args: &Args,
    machine_query: &str,
) -> Result<crate::tui::RemoteOptions> {
    let paths = RemotePaths::default_client_dir()?;
    let store = PairedMachines::load(&paths)?;
    let machine = store
        .find_by_query(machine_query)
        .with_context(|| {
            format!(
                "unknown paired machine '{machine_query}'. Run `bob machines` to list paired hosts or `bob pair --connect <link>` to add one."
            )
        })?
        .clone();

    eprintln!(
        "Connecting to {} ({})…",
        machine.name,
        short_id(&machine.endpoint_id)
    );
    let client = Arc::new(P2pClient::bind(paths, !args.local_only).await?);
    let session = Arc::new(
        tokio::time::timeout(CONNECT_TIMEOUT, client.connect_machine(&machine))
            .await
            .with_context(|| format!("timed out connecting to '{}'", machine.name))?
            .with_context(|| format!("connect to remote machine '{}'", machine.name))?,
    );

    let bootstrap_val = session
        .call(RpcRequest::GetBootstrap)
        .await
        .context("fetch remote host bootstrap")?;
    let bootstrap: BootstrapDto =
        serde_json::from_value(bootstrap_val).context("decode remote bootstrap")?;

    let explicit_workspace = args
        .workspace
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned());
    let target_workspace = explicit_workspace
        .clone()
        .unwrap_or_else(|| bootstrap.default_workspace.clone());

    let selected_session_id: Option<String> = if args.r#continue {
        let list_val = session
            .call(RpcRequest::ListSessions {
                search: None,
                workspace: explicit_workspace.clone(),
                before: None,
                limit: Some(1),
            })
            .await
            .context("list remote sessions")?;
        let list: SessionListDto =
            serde_json::from_value(list_val).context("decode remote session list")?;
        list.page.sessions.first().map(|s| s.id.0.clone())
    } else {
        match args.resume.as_deref() {
            Some("") => sessions::pick_remote_session(
                Arc::clone(&session),
                explicit_workspace.as_deref(),
                &machine.name,
                !args.no_terminal_title,
            )
            .await?
            .map(|id| id.0),
            Some(id) => Some(id.to_owned()),
            None => None,
        }
    };

    let opened: OpenedSessionDto = if let Some(session_id) = selected_session_id {
        let val = session
            .call(RpcRequest::OpenSession {
                session_id: session_id.clone(),
            })
            .await
            .with_context(|| format!("open remote session {session_id}"))?;
        let maybe: Option<OpenedSessionDto> =
            serde_json::from_value(val).context("decode opened remote session")?;
        match maybe {
            Some(opened) => opened,
            None => bail!(
                "remote session '{session_id}' was not found on {}",
                machine.name
            ),
        }
    } else {
        let val = session
            .call(RpcRequest::CreateSession {
                workspace: target_workspace,
                model: args.model.clone(),
                reasoning: args.reasoning.map(|r| r.label().to_owned()),
            })
            .await
            .context("create remote session")?;
        serde_json::from_value(val).context("decode created remote session")?
    };

    Ok(crate::tui::RemoteOptions {
        client,
        session,
        machine_name: machine.name,
        opened,
        page_size: args.limit,
    })
}
