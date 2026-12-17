use super::visual::{Scheduler, Urgency, INPUT_FRAME, STREAM_FRAME};
use super::*;
use bob::kernel::{LiveAttempt, LiveSnapshot, ModelActivity, RunId, SessionId};
use ratatui::{backend::TestBackend, layout::Rect};
use std::sync::Arc;
use tokio::time::Instant;

fn thread() -> ThreadSummary {
    ThreadSummary {
        id: ThreadId("root".into()),
        session: SessionId("session".into()),
        parent_run: None,
        parent_thread: None,
        needs_approval: false,
        activity: None,
        name: "root".into(),
        model: "fixture".into(),
        state: ThreadState::Idle,
        run: None,
    }
}

fn view(sequence: i64) -> View {
    View {
        sequence,
        entry_sequence: 0,
        threads: vec![thread()],
        policies: vec![],
        entries: vec![],
        decisions: vec![],
        operations: vec![],
        error: None,
    }
}

fn app() -> App {
    let mut app = App::new(80);
    app.select(ThreadId("root".into()));
    app.reply(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(view(1)),
    });
    app
}

fn snapshot(revision: u64) -> Arc<LiveSnapshot> {
    Arc::new(LiveSnapshot {
        instance: "runtime".into(),
        revision,
        sequence: 1,
        attempts: vec![Arc::new(LiveAttempt {
            thread: ThreadId("root".into()),
            run: RunId("run".into()),
            operation: OperationId("operation".into()),
            revision,
            activity: ModelActivity::Answering,
            text: format!("stream {revision}"),
            reasoning: vec![],
            truncated: false,
            started_at: std::time::Instant::now(),
            compacting: false,
            stopping: false,
            settled_sequence: None,
            error: None,
        })],
        error: None,
    })
}

#[tokio::test]
async fn unchanged_housekeeping_has_zero_draws() {
    let mut app = app();
    let mut jobs = JoinSet::new();
    app.refresh_visual(&mut jobs);
    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
    terminal.draw(|frame| draw(frame, &mut app)).unwrap();
    let now = Instant::now();
    let mut scheduler = Scheduler::new(now, app.animation_deadline(now));
    for tick in 1..=1000 {
        let now = now + Duration::from_millis(tick * 80);
        if app.refresh_visual(&mut jobs) {
            scheduler.invalidate(now, Urgency::Immediate);
        }
        if scheduler.due(now) {
            terminal.draw(|frame| draw(frame, &mut app)).unwrap();
            scheduler.drawn(now, app.animation_deadline(now));
        }
    }
    assert_eq!(scheduler.draws, 0);
    assert_eq!(scheduler.deadline(), None);
}

#[test]
fn continuous_stream_is_bounded_and_never_postpones_its_deadline() {
    let start = Instant::now();
    let mut scheduler = Scheduler::new(start, None);
    for millis in 1..=1000 {
        let now = start + Duration::from_millis(millis);
        let previous = scheduler.deadline();
        scheduler.invalidate(now, Urgency::Stream);
        if let Some(previous) = previous {
            assert_eq!(scheduler.deadline(), Some(previous));
        }
        assert!(scheduler.deadline().unwrap() <= now + STREAM_FRAME);
        if scheduler.due(now) {
            scheduler.drawn(now, None);
        }
    }
    assert_eq!(scheduler.draws, 30);
    assert!(scheduler.coalesced > 900);
}

#[test]
fn immediate_input_or_error_bypasses_pending_stream_frame() {
    let start = Instant::now();
    let mut scheduler = Scheduler::new(start, None);
    scheduler.invalidate(start + Duration::from_millis(1), Urgency::Stream);
    let input = start + Duration::from_millis(2);
    assert!(!scheduler.due(input));
    scheduler.invalidate(input, Urgency::Immediate);
    assert!(scheduler.due(input));
    scheduler.drawn(input, None);
    assert_eq!(scheduler.deadline(), None);
    scheduler.invalidate(input, Urgency::Stream);
    assert_eq!(scheduler.deadline(), Some(input + STREAM_FRAME));
}

#[test]
fn queued_input_holds_a_frame_for_at_most_one_input_frame() {
    let start = Instant::now();
    let mut scheduler = Scheduler::new(start, None);
    assert_eq!(scheduler.hold_until(), None);
    scheduler.invalidate(start, Urgency::Immediate);
    for millis in [1, 5, 15] {
        scheduler.invalidate(start + Duration::from_millis(millis), Urgency::Immediate);
        assert_eq!(scheduler.hold_until(), Some(start + INPUT_FRAME));
    }
    scheduler.drawn(start + INPUT_FRAME, None);
    assert_eq!(scheduler.hold_until(), None);
}

#[test]
fn a_frame_is_one_synchronized_update() {
    #[derive(Clone, Default)]
    struct Output(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);
    impl io::Write for Output {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let output = Output::default();
    let viewport = ratatui::Viewport::Fixed(Rect::new(0, 0, 8, 1));
    let mut terminal = Terminal::with_options(
        ratatui::backend::CrosstermBackend::new(output.clone()),
        ratatui::TerminalOptions { viewport },
    )
    .unwrap();
    present(&mut terminal, |frame| {
        frame.render_widget(Paragraph::new("bob"), frame.area())
    })
    .unwrap();
    let written = String::from_utf8(output.0.borrow().clone()).unwrap();
    let begin = written.find("\x1b[?2026h").unwrap();
    let text = written.find("bob").unwrap();
    let end = written.find("\x1b[?2026l").unwrap();
    assert!(begin < text && text < end, "{written:?}");
}

#[test]
fn animation_deadline_survives_housekeeping_and_stream_updates() {
    let start = Instant::now();
    let animation = start + Duration::from_millis(100);
    let mut scheduler = Scheduler::new(start, Some(animation));
    assert!(!scheduler.due(start + Duration::from_millis(80)));
    scheduler.invalidate(start + Duration::from_millis(90), Urgency::Stream);
    scheduler.drawn(start + Duration::from_millis(90), Some(animation));
    assert_eq!(scheduler.deadline(), Some(animation));
    assert!(scheduler.due(animation));
    scheduler.drawn(animation, None);
    assert_eq!(scheduler.deadline(), None);
}

#[test]
fn fallback_watermark_only_views_do_not_redraw_but_errors_and_sidebar_changes_do() {
    let mut app = app();
    for sequence in 2..=100 {
        assert!(!app.reply_visual(Reply::View {
            thread: ThreadId("root".into()),
            generation: 0,
            result: Ok(view(sequence)),
        }));
    }
    let mut changed = view(101);
    changed.threads[0].state = ThreadState::Failed;
    assert!(app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(changed),
    }));
    let mut error = view(102);
    error.error = Some("kernel stopped".into());
    assert!(app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(error),
    }));
}

#[test]
fn other_thread_internal_activity_does_not_redraw_frame() {
    let mut app = app();
    let child = |state: ThreadState, activity: Option<ThreadActivity>| ThreadSummary {
        id: ThreadId("child".into()),
        session: SessionId("session".into()),
        parent_run: Some(RunId("run".into())),
        parent_thread: Some(ThreadId("root".into())),
        needs_approval: false,
        activity,
        name: "Scan codebase".into(),
        model: "fixture".into(),
        state,
        run: Some(RunId("child-run".into())),
    };
    let mut initial = view(2);
    initial.threads.push(child(ThreadState::Active, None));
    assert!(app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(initial),
    }));

    // With sidebar closed, child state and internal tool transitions do not redraw the main view.
    let mut child_tool = view(3);
    child_tool.threads.push(child(
        ThreadState::Active,
        Some(ThreadActivity::Tool {
            name: "read_file".into(),
        }),
    ));
    assert!(!app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(child_tool),
    }));

    // With sidebar open, child internal tool activity still doesn't redraw, but state changes do.
    app.sidebar = true;
    let mut child_other_tool = view(4);
    child_other_tool.threads.push(child(
        ThreadState::Active,
        Some(ThreadActivity::Tool {
            name: "grep".into(),
        }),
    ));
    assert!(!app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(child_other_tool),
    }));

    let mut child_done = view(5);
    child_done.threads.push(child(ThreadState::Completed, None));
    assert!(app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(child_done),
    }));
}

#[test]
fn live_content_coalesces_but_new_errors_are_immediate() {
    let mut app = app();
    app.accept_live(snapshot(1));
    assert_eq!(app.live_urgency(&snapshot(2)), Some(Urgency::Stream));
    assert_eq!(app.live_urgency(&snapshot(1)), None);
    let mut watermark = (*snapshot(1)).clone();
    watermark.revision = 2;
    watermark.sequence = 20;
    assert_eq!(app.live_urgency(&watermark), None);
    let mut error = (*snapshot(2)).clone();
    Arc::make_mut(&mut error.attempts[0]).error = Some("stream failed".into());
    assert_eq!(app.live_urgency(&error), Some(Urgency::Immediate));
    app.focus = Focus::Inspector;
    assert_eq!(app.live_urgency(&snapshot(2)), None);
    error.error = Some("kernel failed".into());
    assert_eq!(app.live_urgency(&error), Some(Urgency::Immediate));
}

#[test]
fn animation_only_runs_for_visible_activity_and_receipts_expire_once() {
    let mut app = app();
    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
    app.threads[0].state = ThreadState::Active;
    app.activity.observe(&app.threads);
    terminal.draw(|frame| draw(frame, &mut app)).unwrap();
    let now = Instant::now();
    let animation = app.animation_deadline(now).unwrap();
    assert!(animation > now && animation <= now + Duration::from_millis(100));
    app.pane_mut().unwrap().viewport.height = 0;
    assert_eq!(app.animation_deadline(now), None);
    app.threads[0].state = ThreadState::Idle;
    app.pane_mut().unwrap().receipt = Some(("Sent".into(), now.into_std()));
    assert_eq!(
        app.animation_deadline(now),
        Some(now + Duration::from_secs(3))
    );
    assert_eq!(app.animation_deadline(now + Duration::from_secs(3)), None);
    app.size = Rect::new(0, 0, 10, 4);
    assert_eq!(app.animation_deadline(now), None);
}

#[tokio::test]
async fn scheduled_draw_wakes_without_input_or_housekeeping() {
    let mut events = futures::stream::pending::<io::Result<Event>>();
    let mut jobs = JoinSet::new();
    let mut receiver = None;
    let now = Instant::now();
    let mut tick = tokio::time::interval_at(now + Duration::from_secs(10), Duration::from_secs(10));
    let event = tokio::time::timeout(
        Duration::from_secs(1),
        next_event_or_draw(&mut events, &mut jobs, &mut tick, &mut receiver, Some(now)),
    )
    .await
    .unwrap();
    assert!(event.is_none());
}

#[tokio::test]
async fn scheduled_deadlines_preserve_fairness_between_ready_sources() {
    let mut events = futures::stream::repeat_with(|| {
        Ok(Event::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
        )))
    });
    let mut jobs = JoinSet::new();
    jobs.spawn(async { Reply::Ready(Err("fixture".into())) });
    tokio::task::yield_now().await;
    let (sender, receiver) = tokio::sync::watch::channel(snapshot(0));
    let mut receiver = Some(receiver);
    let mut tick = tokio::time::interval(Duration::from_millis(80));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut observed = [false; 5];
    for revision in 1..=512 {
        sender.send_replace(snapshot(revision));
        let overdue = Instant::now() - Duration::from_secs(1);
        tick.reset_at(overdue);
        let event = next_event_or_draw(
            &mut events,
            &mut jobs,
            &mut tick,
            &mut receiver,
            Some(overdue),
        )
        .await;
        match event {
            Some(NextEvent::Input(_)) => observed[0] = true,
            Some(NextEvent::Reply(_)) => observed[1] = true,
            Some(NextEvent::Tick) => observed[2] = true,
            Some(NextEvent::Live(_)) => observed[3] = true,
            None => observed[4] = true,
        }
        if observed.iter().all(|seen| *seen) {
            break;
        }
    }
    assert_eq!(observed, [true; 5]);
}

#[tokio::test]
async fn disconnected_watch_is_removed_and_housekeeping_continues() {
    let mut events = futures::stream::pending::<io::Result<Event>>();
    let mut jobs = JoinSet::new();
    let (sender, receiver) = tokio::sync::watch::channel(snapshot(1));
    let mut app = app();
    app.live_receiver = Some(receiver);
    drop(sender);
    let now = Instant::now();
    let mut tick = tokio::time::interval_at(now + Duration::from_secs(10), Duration::from_secs(10));
    let event = tokio::time::timeout(
        Duration::from_secs(1),
        next_event(&mut events, &mut jobs, &mut tick, &mut app.live_receiver),
    )
    .await
    .unwrap();
    assert!(matches!(event, NextEvent::Live(None)));
    app.disconnect_live();
    assert!(app.live_receiver.is_none());
    tick.reset_immediately();
    let event = tokio::time::timeout(
        Duration::from_secs(1),
        next_event(&mut events, &mut jobs, &mut tick, &mut app.live_receiver),
    )
    .await
    .unwrap();
    assert!(matches!(event, NextEvent::Tick));
}

#[test]
fn visual_stamp_detects_closed_sidebar_waiting_child_and_session_mode_changes() {
    let mut app = app();
    let mut child = ThreadSummary {
        id: ThreadId("child".into()),
        session: SessionId("session".into()),
        parent_run: Some(RunId("run".into())),
        parent_thread: Some(ThreadId("root".into())),
        needs_approval: false,
        activity: None,
        name: "worker".into(),
        model: "fixture".into(),
        state: ThreadState::Active,
        run: Some(RunId("child-run".into())),
    };
    let mut with_child = view(2);
    with_child.threads.push(child.clone());
    assert!(app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(with_child),
    }));
    assert!(!app.sidebar);

    // Waiting/approval transition on a non-selected child must redraw even with sidebar closed.
    child.needs_approval = true;
    let mut waiting = view(3);
    waiting.threads.push(child);
    assert!(app.reply_visual(Reply::View {
        thread: ThreadId("root".into()),
        generation: 0,
        result: Ok(waiting),
    }));

    // Session permission mode and YOLO changes must change visual_stamp.
    let profile = Profile {
        model: "fixture".into(),
        instructions: String::new(),
        read_only: false,
        max_requests: 1,
        reasoning: ReasoningEffort::Off,
    };
    app.pane_mut().unwrap().session = Some(bob::kernel::SessionSnapshot {
        id: SessionId("session".into()),
        thread: ThreadId("root".into()),
        title: String::new(),
        title_revision: 0,
        workspace: "/workspace".into(),
        profile,
        profile_revision: 0,
        context_epoch: 0,
        policy: Policy::default(),
        permissions: Default::default(),
        policy_revision: 0,
    });
    let normal = app.visual_stamp();
    app.pane_mut()
        .unwrap()
        .session
        .as_mut()
        .unwrap()
        .permissions
        .mode = bob::kernel::PermissionMode::AutoAccept;
    let auto_accept = app.visual_stamp();
    assert_ne!(normal, auto_accept);
    app.pane_mut()
        .unwrap()
        .session
        .as_mut()
        .unwrap()
        .policy
        .yolo = true;
    let yolo = app.visual_stamp();
    assert_ne!(auto_accept, yolo);
}
