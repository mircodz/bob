use anyhow::{bail, Context, Result};
use bob::kernel::{
    ArtifactId, Command, CommandId, EntryKind, Handle, OperationId, OperationState, Receipt,
    SessionPolicy, ThreadId, ThreadState, ThreadSummary, View,
};
#[cfg(test)]
use bob::kernel::{Policy, Profile, ThreadActivity};
#[cfg(test)]
use bob::types::ReasoningEffort;
use crossterm::{
    event::{
        EnableBracketedPaste, EnableMouseCapture, Event, EventStream, KeyCode, KeyEvent,
        KeyEventKind, KeyModifiers,
    },
    execute, queue,
    terminal::{
        enable_raw_mode, BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen,
    },
};
use futures::{Stream, StreamExt};
#[cfg(test)]
use ratatui::style::Modifier;
use ratatui::{
    backend::CrosstermBackend,
    style::Style,
    text::Line,
    widgets::{Block, Paragraph, Wrap},
    Frame, Terminal,
};
use std::{
    collections::HashMap,
    io,
    path::PathBuf,
    pin::Pin,
    task::{Context as TaskContext, Poll},
    time::Duration,
};
use tokio::task::JoinSet;

pub(crate) type Options = bob::application::LaunchOptions;

mod activity;
mod approval;
#[cfg(test)]
mod bash_parity_tests;
mod commands;
mod completion;
mod composer;
mod control_render;
mod diagnose;
mod exploration;
mod handle;
mod inline;
#[cfg(test)]
mod inline_tests;
mod jobs;
mod live;
#[cfg(test)]
mod live_tests;
mod markdown;
mod notify;
#[cfg(test)]
mod output_parity_tests;
mod output_style;
#[cfg(test)]
mod parity_tests;
mod paste_burst;
#[cfg(test)]
mod regressions;
mod render;
#[cfg(test)]
mod runtime_tests;
mod state;
mod stats;
mod style;
mod title;
#[cfg(test)]
mod tool_parity_tests;
mod tool_render;
#[cfg(all(unix, test))]
mod unix_input_tests;
mod visibility;
mod visual;
#[cfg(test)]
mod visual_tests;
#[cfg(all(windows, test))]
mod windows_tests;
use render::draw;
use state::*;

/// What resuming a thread means: continuing a held or interrupted turn where
/// it left off, or giving a stopped or failed agent a new turn with its context
/// intact. Running and finished threads have nothing to resume.
fn resume_command(thread: &ThreadSummary) -> Option<Command> {
    let id = CommandId::new();
    match thread.state {
        ThreadState::Held | ThreadState::Interrupted => Some(Command::Resume {
            id,
            thread: thread.id.clone(),
        }),
        ThreadState::Cancelled | ThreadState::Failed if thread.parent_thread.is_some() => {
            Some(Command::Submit {
                id,
                thread: thread.id.clone(),
                text: "Continue where you stopped.".into(),
            })
        }
        _ => None,
    }
}

fn route(text: &str, thread: &ThreadSummary, policy: Option<&SessionPolicy>) -> Result<Action> {
    let trimmed = text.trim();
    let mut words = trimmed.split_whitespace();
    let verb = words.next().unwrap_or_default();
    let args: Vec<_> = words.collect();
    let id = CommandId::new();
    let command = match (verb, args.as_slice()) {
        ("/stop", []) => Command::StopThread {
            id,
            thread: thread.id.clone(),
        },
        ("/resume", []) => resume_command(thread).unwrap_or(Command::Resume {
            id,
            thread: thread.id.clone(),
        }),
        ("/approve" | "/deny", [operation, revision]) => Command::Decide {
            id,
            operation: OperationId((*operation).into()),
            revision: revision.parse().context("Revision must be an integer")?,
            approve: verb == "/approve",
        },
        ("/resolve", [operation, evidence @ ..]) if !evidence.is_empty() => {
            Command::ResolveUnknown {
                id,
                operation: OperationId((*operation).into()),
                evidence: evidence.join(" "),
            }
        }
        ("/artifact", [artifact]) => {
            return Ok(Action::Artifact(ArtifactId((*artifact).into()), 0))
        }
        ("/artifact", [artifact, offset]) => {
            return Ok(Action::Artifact(
                ArtifactId((*artifact).into()),
                offset
                    .parse()
                    .context("Offset must be a nonnegative integer")?,
            ))
        }
        ("/yolo", args) if args.len() <= 1 => {
            let current = policy
                .context("Current session policy is unavailable; wait for a successful refresh")?;
            let mut policy = current.policy.clone();
            policy.yolo = match args.first().map(|s| s.to_ascii_lowercase()).as_deref() {
                None => !policy.yolo,
                Some("on" | "true" | "1") => true,
                Some("off" | "false" | "0") => false,
                Some(_) => bail!("Usage: /yolo [on|off]"),
            };
            Command::SetPolicy {
                id,
                session: thread.session.clone(),
                policy,
                expected_revision: current.revision,
            }
        }
        (verb, _) if verb.starts_with('/') && verb.len() > 1 && !verb[1..].contains('/') => {
            bail!("Unknown command '{verb}'. Type / to browse commands.")
        }
        _ => Command::Submit {
            id,
            thread: thread.id.clone(),
            text: text.to_owned(),
        },
    };
    Ok(Action::Command(command))
}

async fn initialize(options: Options) -> Result<(bob::application::Application, View)> {
    let page_size = options.page_size;
    let application = bob::application::open_with_titles(options, true).await?;
    let result = application
        .handle
        .transcript(Some(application.session.thread.clone()), None, page_size)
        .await;
    match result {
        Ok(view) => Ok((application, view)),
        Err(error) => {
            let _ = application.handle.shutdown().await;
            Err(error)
        }
    }
}

pub(crate) struct RemoteOptions {
    pub client: std::sync::Arc<bob_p2p::P2pClient>,
    pub session: std::sync::Arc<bob_p2p::P2pSession>,
    pub machine_name: String,
    pub opened: bob::host::dto::OpenedSessionDto,
    pub page_size: usize,
}

pub(crate) async fn run_remote(options: RemoteOptions) -> Result<()> {
    bob::ui::highlight::warm_up();
    let crash_notice = crate::crash::directory().and_then(|directory| {
        let notice = crate::crash::unseen_notice(&directory);
        crate::crash::install(directory);
        notice
    });
    let mut app = App::new(options.page_size);
    app.startup_notice = crash_notice;
    app.remote_host = Some(options.machine_name.clone());
    let remote_handle = handle::RemoteHandle::new(
        options.client,
        options.session,
        options.machine_name,
        options.opened.session.id.clone(),
        options.opened.session.thread.clone(),
        options.opened.view.sequence,
    );
    app.reply(Reply::RemoteReady(Box::new(RemoteLaunchReady {
        handle: remote_handle,
        session: options.opened.session,
        view: options.opened.view,
        models: options.opened.models,
        warning: options.opened.warning,
    })));
    let mut jobs = JoinSet::new();
    app.refresh(&mut jobs);
    run_event_loop(app, jobs).await
}

pub(crate) async fn run(options: Options) -> Result<()> {
    bob::ui::highlight::warm_up();
    let crash_notice = crate::crash::directory().and_then(|directory| {
        let notice = crate::crash::unseen_notice(&directory);
        crate::crash::install(directory);
        notice
    });
    let mut app = App::new(options.page_size);
    app.database = Some(options.database.clone());
    app.startup_notice = crash_notice;
    app.configure(
        options.workspace.clone(),
        options.model.clone().unwrap_or_default(),
    );
    let mut jobs = JoinSet::new();
    let preview = options.clone();
    jobs.spawn(async move {
        let preview = tokio::task::spawn_blocking(move || bob::application::preview(preview))
            .await
            .ok()
            .and_then(Result::ok)
            .flatten();
        Reply::Preview(Box::new(preview))
    });
    jobs.spawn(async move {
        Reply::ApplicationReady(Box::new(
            initialize(options)
                .await
                .map_err(|error| format!("{error:#}")),
        ))
    });
    run_event_loop(app, jobs).await
}

async fn run_event_loop(mut app: App, mut jobs: JoinSet<Reply>) -> Result<()> {
    let mut guard = TerminalGuard::activate_with_titles(true)?;
    let mut terminal = Terminal::new(output())?;
    guard.set_title(terminal.backend_mut(), &app.terminal_title());
    present(&mut terminal, |frame| draw(frame, &mut app))?;
    app.refresh_inline(&mut jobs);
    let mut events = InputEvents {
        events: EventStream::new(),
        guard: &guard,
    };
    let mut tick = housekeeping(HOUSEKEEPING);
    let now = tokio::time::Instant::now();
    let mut scheduler = visual::Scheduler::new(now, app.animation_deadline(now));
    let mut held = None;
    let mut paste_burst = paste_burst::PasteBurst::default();
    let kitty = notify::is_kitty();
    let mut focused = true;
    let mut notified = 0u64;
    let mut root_phase = None;
    let result: Result<()> = async {
        loop {
            guard.record_mode()?;
            let period = if app.voice_busy() { VOICE_POLL } else { HOUSEKEEPING };
            if tick.period() != period {
                tick = housekeeping(period);
            }
            let prefetch = app.pane().is_some_and(render::prefetching);
            let wake_deadline = [held.or(scheduler.deadline()), paste_burst.deadline()]
                .into_iter()
                .flatten()
                .min();
            let event = tokio::select! {
                biased;
                event = next_event_or_draw(
                    &mut events, &mut jobs, &mut tick, &mut app.live_receiver, wake_deadline,
                ) => Some(event),
                () = std::future::ready(()), if prefetch => None,
            };
            let Some(event) = event else {
                if let Some(pane) = app.pane_mut() {
                    render::prefetch(pane, PREFETCH_SLICE);
                }
                continue;
            };
            let mut urgency = None;
            let mut input = false;
            match event {
                Some(NextEvent::Input(event)) => {
                    let Some(event) = event else { break; };
                    input = true;
                    match event? {
                        Event::Key(key) if key.kind != KeyEventKind::Release => {
                            if cfg!(windows) {
                                let mut quit = false;
                                for output in paste_burst.on_key(key, tokio::time::Instant::now()) {
                                    match output {
                                        paste_burst::Output::Key(key) => {
                                            if app.key(key, &mut jobs) {
                                                quit = true;
                                                break;
                                            }
                                            urgency = Some(visual::Urgency::Immediate);
                                        }
                                        paste_burst::Output::Paste(text) => {
                                            app.paste(&text);
                                            urgency = Some(visual::Urgency::Immediate);
                                        }
                                    }
                                }
                                if quit {
                                    break;
                                }
                            } else {
                                if app.key(key, &mut jobs) { break; }
                                urgency = Some(visual::Urgency::Immediate);
                            }
                        }
                        Event::Paste(text) => {
                            if let Some(flushed) = paste_burst.flush() {
                                match flushed {
                                    paste_burst::Output::Key(key) => {
                                        if app.key(key, &mut jobs) {
                                            break;
                                        }
                                    }
                                    paste_burst::Output::Paste(prefix) => app.paste(&prefix),
                                }
                            }
                            app.paste(&text);
                            urgency = Some(visual::Urgency::Immediate);
                        }
                        Event::Mouse(mouse) => {
                            if !matches!(mouse.kind, crossterm::event::MouseEventKind::Moved) {
                                app.mouse(mouse, &mut jobs);
                                urgency = Some(visual::Urgency::Immediate);
                            }
                        }
                        Event::Resize(_, _) => {
                            app.hits.clear();
                            urgency = Some(visual::Urgency::Immediate);
                        }
                        Event::FocusGained => focused = true,
                        Event::FocusLost => focused = false,
                        _ => {}
                    }
                    if urgency.is_some() {
                        app.refresh(&mut jobs);
                    }
                }
                Some(NextEvent::Reply(reply)) => {
                    match reply {
                        Some(Ok(reply)) => {
                            let reply_urgency = visual::reply_urgency(&reply);
                            let failed = visual::failed(&reply);
                            if app.reply_visual(*reply) {
                                urgency = Some(reply_urgency);
                            }
                            if failed {
                                app.refresh_inline(&mut jobs);
                            } else if app.refresh_visual(&mut jobs) {
                                urgency = Some(visual::Urgency::Immediate);
                            }
                        }
                        Some(Err(error)) => {
                            app.status = format!("Background task failed: {error}; pending results are unknown. Restart to inspect.");
                            let notice = app.status.clone();
                            if let Some(pane) = app.pane_mut() { pane.notify_current(notice); }
                            app.reading = false;
                            urgency = Some(visual::Urgency::Immediate);
                        }
                        None => {}
                    }
                }
                Some(NextEvent::Tick) => {
                    if app.poll_voice() {
                        urgency = Some(visual::Urgency::Immediate);
                    }
                    if app.refresh_visual(&mut jobs) {
                        urgency = Some(visual::Urgency::Immediate);
                    }
                }
                Some(NextEvent::Live(snapshot)) => {
                    if let Some(snapshot) = snapshot {
                        urgency = app.live_urgency(&snapshot);
                        app.accept_live(snapshot);
                        if app.refresh_visual(&mut jobs) {
                            urgency = Some(visual::Urgency::Immediate);
                        }
                    } else {
                        app.disconnect_live();
                        app.refresh(&mut jobs);
                        urgency = Some(visual::Urgency::Immediate);
                    }
                }
                None => {}
            }
            if let Some(flushed) = paste_burst.flush_if_due(tokio::time::Instant::now()) {
                match flushed {
                    paste_burst::Output::Key(key) => {
                        if app.key(key, &mut jobs) {
                            break;
                        }
                    }
                    paste_burst::Output::Paste(text) => app.paste(&text),
                }
                urgency = Some(visual::Urgency::Immediate);
                app.refresh(&mut jobs);
            }
            guard.record_mode()?;
            if let Some(root) = app.threads.iter().find(|thread| thread.parent_thread.is_none()) {
                let any_needs_input = app.threads.iter().any(|thread| {
                    thread.session == root.session
                        && (thread.needs_approval
                            || thread.activity == Some(bob::kernel::ThreadActivity::Approval))
                });
                let phase = if any_needs_input {
                    notify::Phase::NeedsInput
                } else {
                    notify::phase(root)
                };
                if let Some(message) = root_phase.and_then(|previous| notify::message(previous, phase)) {
                    if kitty || !focused {
                        notified += 1;
                        let title = app.terminal_title();
                        notify::send(terminal.backend_mut(), kitty, notified, &title, message);
                    }
                }
                root_phase = Some(phase);
            }
            let now = tokio::time::Instant::now();
            if let Some(urgency) = urgency {
                scheduler.invalidate(now, urgency);
            }
            held = None;
            if scheduler.due(now) {
                let hold = scheduler
                    .hold_until()
                    .filter(|until| input && now < *until && input_pending());
                if hold.is_some() {
                    held = hold;
                } else {
                    guard.set_title(terminal.backend_mut(), &app.terminal_title());
                    let frame_started = tokio::time::Instant::now();
                    let inline_revision = app.pane().map(|pane| pane.inline.revision());
                    present(&mut terminal, |frame| draw(frame, &mut app))?;
                    app.refresh_inline(&mut jobs);
                    let now = tokio::time::Instant::now();
                    scheduler.drawn(now, app.animation_deadline(frame_started));
                    if inline_revision != app.pane().map(|pane| pane.inline.revision())
                        || app.pane().is_some_and(|pane| pane.live_segments.pending())
                    {
                        scheduler.invalidate(now, visual::Urgency::Stream);
                    }
                }
            }
        }
        Ok(())
    }.await;
    jobs.abort_all();
    drop(events);
    drop(terminal);
    let restoration = guard.restore();
    drop(guard);
    let shutdown = if let Some(handle) = app.handle {
        handle.shutdown().await
    } else {
        Ok(())
    };
    result?;
    restoration?;
    shutdown?;
    if let Some(error) = app.startup_error {
        anyhow::bail!("{error}");
    }
    if let Some(session) = app.threads.first().map(|thread| &thread.session) {
        if let Some(host) = &app.remote_host {
            println!("Resume this session with: bob --remote {host} --resume {session}");
        } else {
            let deleted = app
                .database
                .as_deref()
                .and_then(|db| bob::kernel::delete_if_empty(db, session).ok())
                .unwrap_or(false);
            if !deleted {
                println!("Resume this session with: bob --resume {session}");
            }
        }
    }
    Ok(())
}

enum NextEvent {
    Input(Option<io::Result<Event>>),
    Reply(Option<Result<Box<Reply>, tokio::task::JoinError>>),
    Tick,
    Live(Option<std::sync::Arc<bob::kernel::LiveSnapshot>>),
}

async fn next_event(
    events: &mut (impl Stream<Item = io::Result<Event>> + Unpin),
    jobs: &mut JoinSet<Reply>,
    tick: &mut tokio::time::Interval,
    receiver: &mut Option<tokio::sync::watch::Receiver<std::sync::Arc<bob::kernel::LiveSnapshot>>>,
) -> NextEvent {
    tokio::select! {
        event = events.next() => NextEvent::Input(event),
        reply = jobs.join_next(), if !jobs.is_empty() => NextEvent::Reply(reply.map(|result| result.map(Box::new))),
        _ = tick.tick() => NextEvent::Tick,
        snapshot = live::changed(receiver) => NextEvent::Live(snapshot),
    }
}

async fn next_event_or_draw(
    events: &mut (impl Stream<Item = io::Result<Event>> + Unpin),
    jobs: &mut JoinSet<Reply>,
    tick: &mut tokio::time::Interval,
    receiver: &mut Option<tokio::sync::watch::Receiver<std::sync::Arc<bob::kernel::LiveSnapshot>>>,
    deadline: Option<tokio::time::Instant>,
) -> Option<NextEvent> {
    tokio::select! {
        event = next_event(events, jobs, tick, receiver) => Some(event),
        _ = visual::wait(deadline) => None,
    }
}

/// Every event is followed by a refresh, so this timer only retries failed reads.
const HOUSEKEEPING: Duration = Duration::from_secs(1);
/// Idle transcript layout runs in slices this long, so input waits at most one slice.
const PREFETCH_SLICE: Duration = Duration::from_millis(4);
/// Dictation reports progress only when polled.
const VOICE_POLL: Duration = Duration::from_millis(80);

fn housekeeping(period: Duration) -> tokio::time::Interval {
    let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    tick
}

/// Whether more terminal input is already queued, so the next frame can include it.
fn input_pending() -> bool {
    crossterm::event::poll(Duration::ZERO).unwrap_or(false)
}

/// Terminal output that reaches the terminal once per frame instead of once per kilobyte; on
/// Windows every unbuffered write is a separate console call.
pub(crate) fn output() -> CrosstermBackend<io::BufWriter<io::Stdout>> {
    CrosstermBackend::new(io::BufWriter::with_capacity(1 << 20, io::stdout()))
}

/// Draws one frame as a synchronized update, so the terminal shows it all at once.
pub(crate) fn present<W: io::Write>(
    terminal: &mut Terminal<CrosstermBackend<W>>,
    render: impl FnOnce(&mut Frame),
) -> io::Result<()> {
    queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
    terminal.draw(render)?;
    execute!(terminal.backend_mut(), EndSynchronizedUpdate)
}

fn clipped(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push_str(" … [preview truncated; inspect artifact]");
    }
    result
}

const NOTICE_MAX_CHARS: usize = 16_384;

fn clip_notice(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        result.push_str(" … [truncated]");
    }
    result
}

fn sanitize_buffer(buffer: &mut ratatui::buffer::Buffer) {
    for cell in &mut buffer.content {
        let symbol = cell.symbol();
        if symbol
            .as_bytes()
            .iter()
            .all(|&byte| (0x20..0x7f).contains(&byte))
        {
            continue;
        }
        if symbol.chars().any(char::is_control) {
            let clean: String = symbol
                .chars()
                .filter(|character| !character.is_control())
                .collect();
            cell.set_symbol(if clean.is_empty() { " " } else { &clean });
        }
    }
}

pub(crate) struct InputEvents<'a> {
    events: EventStream,
    guard: &'a TerminalGuard,
}

impl Stream for InputEvents<'_> {
    type Item = io::Result<Event>;

    fn poll_next(self: Pin<&mut Self>, context: &mut TaskContext<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        if let Err(error) = this.guard.record_mode() {
            return Poll::Ready(Some(Err(error)));
        }
        let result = Pin::new(&mut this.events).poll_next(context);
        if result.is_pending() {
            if let Err(error) = this.guard.record_mode() {
                return Poll::Ready(Some(Err(error)));
            }
        }
        result
    }
}

pub(crate) struct TerminalGuard {
    active: bool,
    title: std::cell::RefCell<bob::ui::terminal::title::TerminalTitle>,
    #[cfg(windows)]
    modes: bob::ui::terminal::windows::SavedConsoleModes,
}

impl TerminalGuard {
    pub(crate) fn events(&self) -> InputEvents<'_> {
        InputEvents {
            events: EventStream::new(),
            guard: self,
        }
    }

    pub(crate) fn activate_with_titles(enabled: bool) -> io::Result<Self> {
        let mut guard = Self::activate()?;
        *guard.title.get_mut() = bob::ui::terminal::title::TerminalTitle::new(enabled);
        Ok(guard)
    }

    pub(crate) fn set_title(&self, output: &mut impl io::Write, title: &str) {
        let _ = self.title.borrow_mut().update(output, title);
    }

    pub(crate) fn activate() -> io::Result<Self> {
        #[cfg(windows)]
        let modes = bob::ui::terminal::windows::SavedConsoleModes::capture()?;
        let guard = Self {
            active: true,
            title: std::cell::RefCell::new(bob::ui::terminal::title::TerminalTitle::new(false)),
            #[cfg(windows)]
            modes,
        };
        enable_raw_mode()?;
        guard.record_mode()?;
        #[cfg(windows)]
        guard.modes.enable_ansi_output()?;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture,
            crossterm::event::EnableFocusChange
        )?;
        Ok(guard)
    }

    fn record_mode(&self) -> io::Result<()> {
        #[cfg(windows)]
        self.modes.input.ensure_record_mode()?;
        Ok(())
    }

    pub(crate) fn restore(&mut self) -> io::Result<()> {
        let _ = self.title.get_mut().restore(&mut io::stdout());
        let terminal = if std::mem::take(&mut self.active) {
            bob::ui::terminal::restore_terminal()
        } else {
            Ok(())
        };
        #[cfg(windows)]
        let modes = self.modes.restore();
        #[cfg(not(windows))]
        let modes = Ok(());
        terminal.and(modes)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

#[cfg(all(windows, test))]
use bob::ui::terminal::windows::ConsoleInput;

#[cfg(test)]
mod tests {
    use super::*;
    use bob::kernel::{Entry, RunId, SessionId};
    use bob::ui::theme::Palette;
    use ratatui::{backend::TestBackend, buffer::Buffer, style::Color};

    #[test]
    fn pasted_windows_and_lone_carriage_returns_preserve_multiline_unicode() {
        let mut app = App::new(80);
        let status = app.status.clone();
        app.paste("é\r\n界\r🦀");
        assert_eq!(
            app.draft_mut().resolved_text().as_deref(),
            Some("é\n界\n🦀")
        );
        assert!(app.draft_mut().text.starts_with("[Pasted text #1"));
        assert_eq!(app.status, status);
    }

    fn rendered(app: &mut App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(180, 40)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        assert!(buffer
            .content
            .iter()
            .all(|cell| !cell.symbol().chars().any(char::is_control)));
        buffer
    }

    fn screen_text(buffer: &Buffer) -> String {
        buffer
            .content
            .chunks(usize::from(buffer.area.width))
            .map(|row| {
                let mut text = String::new();
                let mut column = 0;
                while column < row.len() {
                    let symbol = row[column].symbol();
                    text.push_str(symbol);
                    column += Line::raw(symbol).width().max(1);
                }
                text
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn buffer_guard_removes_all_terminal_controls_without_changing_style_or_unicode() {
        let controls: String = ('\u{0}'..='\u{1f}').chain('\u{7f}'..='\u{9f}').collect();
        let unicode = "e\u{301}";
        let style = Style::default().fg(Color::Red).add_modifier(Modifier::BOLD);
        let mut terminal = Terminal::new(TestBackend::new(3, 1)).unwrap();
        terminal
            .draw(|frame| {
                let buffer = frame.buffer_mut();
                buffer[(0, 0)]
                    .set_symbol(&format!("{controls}{unicode}{controls}"))
                    .set_style(style);
                buffer[(1, 0)].set_symbol(&controls).set_style(style);
                buffer[(2, 0)].set_symbol("λ").set_style(style);
                sanitize_buffer(buffer);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(0, 0)].symbol(), unicode);
        assert_eq!(buffer[(1, 0)].symbol(), " ");
        assert_eq!(buffer[(2, 0)].symbol(), "λ");
        for cell in &buffer.content {
            assert_eq!(cell.fg, Color::Red);
            assert!(cell.modifier.contains(Modifier::BOLD));
        }
    }

    #[test]
    fn rendered_untrusted_content_is_inert_and_source_content_is_unchanged() {
        let unicode = "café 界 e\u{301} 👩\u{200d}💻";
        for payload in [
            "\u{1b}[2J\u{1b}[H",
            "\u{1b}]52;c;YQ==\u{7}",
            "\u{1b}]0;title\u{1b}\\",
            "\u{9d}52;c;YQ==\u{9c}\u{9b}2J",
            "\u{0}\u{8}\u{b}\u{c}\u{7f}\u{85}\u{90}",
        ] {
            let text = format!("{unicode}{payload} end");
            let mut app = App::new(80);
            let mut selected = thread("root");
            selected.name = format!("名{payload}");
            selected.parent_thread = Some(ThreadId("parent".into()));
            selected.state = ThreadState::Active;
            selected.id = ThreadId(format!("id{payload}"));
            app.select(selected.id.clone());
            app.threads.push(selected.clone());
            app.sidebar = true;
            app.status = text.clone();
            let pane = app.pane_mut().unwrap();
            pane.draft.insert(&text);
            pane.notice = text.clone();
            pane.view = Some(View {
                policies: vec![],
                sequence: 1,
                entry_sequence: 1,
                threads: vec![],
                entries: vec![Entry {
                    sequence: 1,
                    sender: None,
                    parent_guidance: false,
                    submission: None,
                    thread: selected.id.clone(),
                    kind: EntryKind::Notice,
                    text: text.clone(),
                    artifact: Some(ArtifactId(format!("reference{payload}"))),
                    operation: None,
                    tool: None,
                    is_preview: false,
                    visible_text_bytes: None,
                    thinking: None,
                    attachments: Vec::new(),
                }],
                decisions: vec![],
                operations: vec![],
                error: Some(text.clone()),
            });
            let source_view = serde_json::to_value(&pane.view).unwrap();
            let buffer = rendered(&mut app);
            let screen = screen_text(&buffer);
            assert!(screen.contains(unicode), "{screen}");
            assert!(screen.contains("Kernel error"));
            assert!(screen.contains("Working"), "{screen}");
            assert!(buffer.content.iter().any(|cell| {
                cell.symbol() == "名"
                    && cell.bg == Palette::INPUT_BG()
                    && cell.modifier.contains(Modifier::BOLD)
            }));
            assert!(buffer
                .content
                .iter()
                .any(|cell| { cell.symbol() == "K" && cell.fg == Palette::ERROR() }));

            let artifact_id = ArtifactId(format!("artifact{payload}"));
            app.pane_mut().unwrap().inspector = Some(Inspector {
                target: InspectionTarget::Artifact(artifact_id.clone()),
                previous: Default::default(),
                title: format!("Artifact {artifact_id}"),
                text: text.clone(),
                offset: 0,
                next: None,
                total: text.len(),
                scroll: 0,
                pending: false,
            });
            app.focus = Focus::Inspector;
            let screen = screen_text(&rendered(&mut app));
            assert!(screen.contains("Artifact artifact"));
            assert!(screen.contains(unicode));
            let pane = app.pane().unwrap();
            assert_eq!(
                pane.inspector.as_ref().unwrap().title,
                format!("Artifact {artifact_id}")
            );
            assert_eq!(pane.inspector.as_ref().unwrap().text, text);
            assert_eq!(pane.draft.text, text);
            assert_eq!(pane.notice, text);
            assert_eq!(app.status, text);
            assert_eq!(app.threads[0].name, selected.name);
            assert_eq!(app.threads[0].state, selected.state);
            assert_eq!(app.selected.as_ref(), Some(&selected.id));
            assert_eq!(serde_json::to_value(&pane.view).unwrap(), source_view);
        }
    }

    #[test]
    fn initial_loading_frame_renders_an_editable_draft_without_a_provider() {
        let mut app = App::new(80);
        app.draft_mut().insert("draft 界é");
        app.draft_mut()
            .key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        app.draft_mut()
            .key(KeyEvent::new(KeyCode::Char('λ'), KeyModifiers::NONE));
        let buffer = rendered(&mut app);
        let screen = screen_text(&buffer);
        assert!(app.handle.is_none());
        assert!(app.selected.is_none());
        assert!(screen.contains("Initializing provider and kernel"));
        assert_eq!(buffer[(5, 37)].symbol(), "›");
        assert_eq!(buffer[(7, 37)].bg, Palette::INPUT_BG());
        assert_eq!(buffer[(7, 37)].modifier, Modifier::empty());
        assert!(screen.contains("draft 界λé"));
        assert_eq!(app.loading_draft.text, "draft 界λé");
        assert_eq!(app.loading_draft.cursor, "draft 界λ".len());
    }

    fn thread(name: &str) -> ThreadSummary {
        ThreadSummary {
            id: ThreadId(name.into()),
            session: SessionId("session".into()),
            parent_run: None,
            parent_thread: None,
            needs_approval: false,
            activity: Some(ThreadActivity::Model),
            name: name.into(),
            model: "test".into(),
            state: ThreadState::Active,
            run: Some(RunId(format!("run-{name}"))),
        }
    }

    #[test]
    fn commands_capture_selected_thread_and_run() {
        let child = thread("child");
        let Action::Command(Command::Submit { thread, text, .. }) =
            route("hello", &child, None).unwrap()
        else {
            panic!("submit expected")
        };
        assert_eq!(thread, child.id);
        assert_eq!(text, "hello");
        // Multi-segment filesystem paths or routes must submit as normal messages, not slash commands.
        let Action::Command(Command::Submit { text, .. }) =
            route("/Users/dev/project/main.rs please check", &child, None).unwrap()
        else {
            panic!("path message should submit")
        };
        assert_eq!(text, "/Users/dev/project/main.rs please check");
        assert!(route("/unknowncmd", &child, None).is_err());
        let Action::Command(Command::StopThread { thread, .. }) =
            route("/stop", &child, None).unwrap()
        else {
            panic!("stop expected")
        };
        assert_eq!(thread, child.id);
        assert!(route("/approve operation", &child, None).is_err());
        let Action::Command(Command::Decide {
            approve, revision, ..
        }) = route("/deny operation 7", &child, None).unwrap()
        else {
            panic!("decision expected")
        };
        assert!(!approve);
        assert_eq!(revision, 7);
    }

    #[test]
    fn yolo_preserves_plan_and_explicit_denials() {
        let selected = thread("selected");
        let policy = Policy {
            yolo: false,
            plan: true,
            denied_tools: ["bash".into()].into_iter().collect(),
        };
        let Action::Command(Command::SetPolicy {
            session,
            policy: next,
            ..
        }) = route(
            "/yolo",
            &selected,
            Some(&SessionPolicy {
                session: selected.session.clone(),
                policy: policy.clone(),
                revision: 3,
            }),
        )
        .unwrap()
        else {
            panic!("policy expected")
        };
        assert_eq!(session, selected.session);
        assert!(next.yolo);
        assert!(next.plan);
        assert_eq!(next.denied_tools, policy.denied_tools);
        assert!(route("/yolo", &selected, None).is_err());
    }

    #[test]
    fn delayed_receipt_never_clears_another_threads_draft() {
        let mut app = App::new(80);
        app.loading_draft.insert("loading draft");
        let first = thread("first");
        let second = thread("second");
        app.select(first.id.clone());
        app.draft_mut().insert("sent");
        app.select(second.id.clone());
        app.draft_mut().insert("second draft");
        let revision = app.panes[&first.id].draft.revision;
        app.panes.get_mut(&first.id).unwrap().pending = Some(1);
        app.reply(Reply::Command {
            focus_epoch: 0,
            revision,
            epoch: 1,
            inspection_epoch: 0,
            thread: first.id.clone(),
            submitted: "sent".into(),
            result: Ok(Outcome::Receipt(Receipt {
                session: first.session,
                thread: first.id.clone(),
                sequence: 1,
                detail: "accepted".into(),
            })),
        });
        assert_eq!(app.draft_mut().text, "second draft");
        assert!(app.panes[&first.id].draft.text.is_empty());
        assert_eq!(app.loading_draft.text, "loading draft");
    }

    #[test]
    fn editing_while_pending_preserves_the_new_draft() {
        let mut app = App::new(80);
        let selected = thread("selected");
        app.select(selected.id.clone());
        app.draft_mut().insert("new draft");
        app.pane_mut().unwrap().pending = Some(1);
        app.reply(Reply::Command {
            focus_epoch: 0,
            revision: 0,
            epoch: 1,
            inspection_epoch: 0,
            thread: selected.id.clone(),
            submitted: "old draft".into(),
            result: Ok(Outcome::Receipt(Receipt {
                session: selected.session,
                thread: selected.id,
                sequence: 1,
                detail: "accepted".into(),
            })),
        });
        assert_eq!(app.draft_mut().text, "new draft");
    }

    #[test]
    fn initialization_preserves_the_editable_draft_and_cursor() {
        let mut app = App::new(80);
        app.draft_mut().insert("draft while loading");
        app.draft_mut()
            .key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        let cursor = app.loading_draft.cursor;
        app.select_initial(ThreadId("root".into()));
        assert_eq!(app.draft_mut().text, "draft while loading");
        assert_eq!(app.draft_mut().cursor, cursor);
        assert!(app.loading_draft.text.is_empty());
    }

    #[test]
    fn stale_page_result_does_not_replace_current_page_state() {
        let mut app = App::new(80);
        let thread = ThreadId("root".into());
        app.select(thread.clone());
        app.pane_mut().unwrap().generation = 2;
        app.pane_mut().unwrap().notice = "current page".into();
        app.reply(Reply::View {
            thread,
            generation: 1,
            result: Err("stale failure".into()),
        });
        assert_eq!(app.pane().unwrap().notice, "current page");
    }

    #[test]
    fn unicode_editing_keeps_byte_boundaries() {
        let mut draft = Draft::default();
        draft.insert("a界é");
        draft.key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        draft.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
        draft.insert("λ");
        assert_eq!(draft.text, "aλé");
    }

    #[test]
    fn submission_mentions_render_filename_only_and_skip_emails_and_fences() {
        let mut app = App::new(80);
        let root = thread("root");
        app.select(root.id.clone());
        app.threads.push(root.clone());
        app.pane_mut().unwrap().view = Some(View {
            policies: vec![],
            sequence: 1,
            entry_sequence: 1,
            threads: vec![],
            entries: vec![Entry {
                sequence: 1,
                sender: None,
                parent_guidance: false,
                submission: None,
                thread: root.id,
                kind: EntryKind::Submission,
                text: "check @src/tui/render.rs and user@example.com\n```\n@src/raw/kept.rs\n```"
                    .into(),
                artifact: None,
                operation: None,
                tool: None,
                is_preview: false,
                visible_text_bytes: None,
                thinking: None,
                attachments: Vec::new(),
            }],
            decisions: vec![],
            operations: vec![],
            error: None,
        });
        let buffer = rendered(&mut app);
        let screen = screen_text(&buffer);
        assert!(screen.contains("@render.rs"), "{screen}");
        assert!(!screen.contains("@src/tui/render.rs"), "{screen}");
        assert!(screen.contains("user@example.com"), "{screen}");
        assert!(screen.contains("@src/raw/kept.rs"), "{screen}");
    }

    #[test]
    fn sidebar_mouse_scroll_click_focus_and_vim_keys_work() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        let mut app = App::new(80);
        app.sidebar = true;
        let root = thread("root");
        app.threads.push(root.clone());
        for i in 1..=50 {
            let mut child = thread(&format!("agent-{i}"));
            child.parent_thread = Some(root.id.clone());
            child.state = ThreadState::Active;
            app.threads.push(child);
        }
        app.select(root.id.clone());
        let _ = rendered(&mut app);
        assert!(app.sidebar_area.width > 0);
        let col = app.sidebar_area.x + 2;
        let row = app.sidebar_area.y + 3;
        let mut jobs = JoinSet::new();

        // Scrolling inside the sidebar scrolls sidebar_scroll without jumping back on redraw.
        app.mouse(
            MouseEvent {
                kind: MouseEventKind::ScrollDown,
                column: col,
                row,
                modifiers: KeyModifiers::NONE,
            },
            &mut jobs,
        );
        assert!(app.sidebar_scroll > 0);
        assert!(!app.sidebar_follow_selected);
        let scrolled = app.sidebar_scroll;
        let _ = rendered(&mut app);
        assert_eq!(app.sidebar_scroll, scrolled);

        // Clicking a thread row in the sidebar selects it while preserving composer focus.
        let thread_hit = app
            .hits
            .iter()
            .find(|hit| matches!(&hit.action, HitAction::Thread(id) if id.0 != "root"))
            .unwrap();
        let target_col = thread_hit.area.x + 1;
        let target_row = thread_hit.area.y;
        let target_id = match &thread_hit.action {
            HitAction::Thread(id) => id.clone(),
            _ => unreachable!(),
        };
        app.focus = Focus::Composer;
        app.mouse(
            MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: target_col,
                row: target_row,
                modifiers: KeyModifiers::NONE,
            },
            &mut jobs,
        );
        assert_eq!(app.selected.as_ref(), Some(&target_id));
        assert_eq!(app.focus, Focus::Composer);

        // In Focus::Sidebar, j/k and PageUp/PageDown navigate threads.
        app.focus = Focus::Sidebar;
        let before = app.selected.clone();
        app.key(
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
            &mut jobs,
        );
        assert_ne!(app.selected, before);
        app.key(
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE),
            &mut jobs,
        );
        assert_eq!(app.selected, before);
    }

    #[test]
    fn status_bar_shows_model_and_clips_long_workspace_path() {
        let mut app = App::new(80);
        let root = thread("root");
        app.threads.push(root.clone());
        app.select(root.id.clone());
        app.model = Some("claude-opus-4-6".into());
        app.workspace = Some(PathBuf::from(
            "/very/deep/nested/workspace/directory/path/that/should/clip/nicely/project-repo",
        ));
        app.branch = Some("main".into());
        let mut terminal = Terminal::new(TestBackend::new(80, 20)).unwrap();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let screen = screen_text(terminal.backend().buffer());
        let footer = screen.lines().last().unwrap();
        assert!(footer.contains("claude-opus-4-6"), "{footer}");
        assert!(footer.contains("⎇ main"), "{footer}");
        assert!(footer.contains("project-repo"), "{footer}");
    }
}
