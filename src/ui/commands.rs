pub const COMMANDS: &[(&str, &str)] = &[
    ("/new", "start a fresh session (new conversation)"),
    (
        "/fork",
        "fork this conversation into an independent session",
    ),
    ("/rename", "rename the current session"),
    ("/clear", "clear the conversation context (agent forgets)"),
    (
        "/unwind",
        "remove your last message and what followed; edit it in the composer",
    ),
    ("/copy", "copy the last message to the clipboard"),
    ("/usage", "show token usage (session + all-time)"),
    ("/stats", "open the usage statistics dashboard"),
    ("/context", "show context-window usage"),
    (
        "/diagnose",
        "check this session for problems and likely causes",
    ),
    ("/compact", "summarize & free up context now"),
    (
        "/yolo",
        "bypass permission prompts (denials and plan mode still apply)",
    ),
    ("/plan", "toggle read-only plan mode"),
    ("/model", "show the current model"),
    ("/models", "list & switch models"),
    (
        "/reasoning",
        "set reasoning effort (off/low/medium/high/max)",
    ),
    ("/theme", "switch color theme (dark/light/…)"),
    ("/voice", "switch the voice dictation model"),
    ("/jobs", "list, inspect, or stop background jobs"),
    (
        "/stop",
        "stop the agent you are viewing (or main) and its agents",
    ),
    (
        "/resume",
        "continue the agent you are viewing after a stop or crash",
    ),
    ("/memory", "show saved memories (repo + global)"),
    ("/init", "generate an AGENTS.md describing this project"),
    ("/mcp", "list or reload MCP servers"),
    ("/lsp", "list or reload language servers"),
    ("/exit", "quit bob"),
];

pub const INIT_PROMPT: &str = "Create an AGENTS.md file in the project root that will help future \
    coding assistants work effectively here. Explore the codebase first (build files, README, \
    directory layout, existing conventions), then write a concise AGENTS.md covering: what the \
    project is, how to build/test/lint/run it (the exact commands), the high-level architecture \
    and where key things live, and any important conventions or gotchas. Keep it tight and \
    factual — no fluff. If an AGENTS.md already exists, improve it rather than overwriting good \
    content.";
