export function prepareApproval(opened) {
  const { session, view, metadata } = opened;
  const command = "bun run import -- trips.gpx";
  session.title = "Import GPX tracks";
  const thread = view.threads[0];
  thread.needs_approval = true;
  thread.activity = { kind: "approval" };
  metadata.jobs = [];
  metadata.queue.pending = [];
  view.entries = [
    { kind: "submission", text: "Import the weekend hikes. Skip any trails already in my library." },
    { kind: "assistant", text: "I found **18 tracks** in `trips.gpx`. Three match existing trails. I’ll import the other 15 and leave your saved routes untouched." },
  ].map((entry, i) => ({ ...entry, thread: thread.id, sequence: i + 1 }));
  view.decisions = [{
    operation: "import", thread: thread.id, name: "bash", revision: 1, preview: command,
    presentation: { title: "Run command", target: null, body: { kind: "command", command }, details: [] },
  }];
  view.sequence = view.entry_sequence = metadata.sequence = view.entries.length;
}
