import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import c from "highlight.js/lib/languages/c";
import cpp from "highlight.js/lib/languages/cpp";
import css from "highlight.js/lib/languages/css";
import diff from "highlight.js/lib/languages/diff";
import go from "highlight.js/lib/languages/go";
import ini from "highlight.js/lib/languages/ini";
import javascript from "highlight.js/lib/languages/javascript";
import json from "highlight.js/lib/languages/json";
import markdown from "highlight.js/lib/languages/markdown";
import python from "highlight.js/lib/languages/python";
import rust from "highlight.js/lib/languages/rust";
import sql from "highlight.js/lib/languages/sql";
import typescript from "highlight.js/lib/languages/typescript";
import xml from "highlight.js/lib/languages/xml";
import yaml from "highlight.js/lib/languages/yaml";

hljs.registerLanguage("bash", bash);
hljs.registerLanguage("sh", bash);
hljs.registerLanguage("shell", bash);
hljs.registerLanguage("zsh", bash);
hljs.registerLanguage("c", c);
hljs.registerLanguage("cpp", cpp);
hljs.registerLanguage("css", css);
hljs.registerLanguage("scss", css);
hljs.registerLanguage("diff", diff);
hljs.registerLanguage("patch", diff);
hljs.registerLanguage("go", go);
hljs.registerLanguage("toml", ini);
hljs.registerLanguage("ini", ini);
hljs.registerLanguage("javascript", javascript);
hljs.registerLanguage("js", javascript);
hljs.registerLanguage("jsx", javascript);
hljs.registerLanguage("mjs", javascript);
hljs.registerLanguage("cjs", javascript);
hljs.registerLanguage("json", json);
hljs.registerLanguage("jsonc", json);
hljs.registerLanguage("markdown", markdown);
hljs.registerLanguage("md", markdown);
hljs.registerLanguage("python", python);
hljs.registerLanguage("py", python);
hljs.registerLanguage("rust", rust);
hljs.registerLanguage("rs", rust);
hljs.registerLanguage("sql", sql);
hljs.registerLanguage("typescript", typescript);
hljs.registerLanguage("ts", typescript);
hljs.registerLanguage("tsx", typescript);
hljs.registerLanguage("mts", typescript);
hljs.registerLanguage("cts", typescript);
hljs.registerLanguage("html", xml);
hljs.registerLanguage("xml", xml);
hljs.registerLanguage("svg", xml);
hljs.registerLanguage("yaml", yaml);
hljs.registerLanguage("yml", yaml);

const MAX_HIGHLIGHT_CHARS = 200_000;

const EXT_TO_LANG: Record<string, string> = {
  rs: "rust",
  ts: "typescript",
  tsx: "typescript",
  mts: "typescript",
  cts: "typescript",
  js: "javascript",
  jsx: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  json: "json",
  jsonc: "json",
  css: "css",
  scss: "css",
  html: "html",
  htm: "html",
  xml: "xml",
  svg: "xml",
  py: "python",
  pyi: "python",
  go: "go",
  c: "c",
  h: "c",
  cc: "cpp",
  cpp: "cpp",
  cxx: "cpp",
  hpp: "cpp",
  hh: "cpp",
  sh: "bash",
  bash: "bash",
  zsh: "bash",
  fish: "bash",
  toml: "toml",
  ini: "ini",
  cfg: "ini",
  conf: "ini",
  yaml: "yaml",
  yml: "yaml",
  sql: "sql",
  md: "markdown",
  markdown: "markdown",
  mdx: "markdown",
  diff: "diff",
  patch: "diff",
};

const BASENAME_TO_LANG: Record<string, string> = {
  makefile: "bash",
  dockerfile: "bash",
  ".bashrc": "bash",
  ".zshrc": "bash",
  ".profile": "bash",
  ".env": "ini",
  "cargo.lock": "toml",
  "justfile": "bash",
};

export function languageForPath(path?: string | null): string | null {
  if (!path) return null;
  const clean = path.trim().replace(/\\/g, "/");
  const base = (clean.split("/").pop() || "").toLowerCase();
  if (!base) return null;
  if (BASENAME_TO_LANG[base]) return BASENAME_TO_LANG[base];
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || dot === base.length - 1) return null;
  const ext = base.slice(dot + 1);
  return EXT_TO_LANG[ext] ?? null;
}

const SHELL_LANGS = new Set(["bash", "sh", "shell", "zsh"]);
const SHELL_KEYWORDS = new Set([
  "if",
  "then",
  "else",
  "elif",
  "fi",
  "for",
  "in",
  "do",
  "done",
  "while",
  "until",
  "case",
  "esac",
  "function",
  "export",
  "local",
  "readonly",
  "declare",
  "unset",
  "return",
  "exit",
  "break",
  "continue",
]);
const SUBSHELL_CMD_NAMES = new Set(["bash", "sh", "zsh", "dash", "ksh"]);
const SHELL_COMMAND_WRAPPERS = new Set(["sudo", "env", "nohup", "time", "command", "exec"]);

function escapeHtml(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function span(cls: string, raw: string): string {
  return `<span class="${cls}">${escapeHtml(raw)}</span>`;
}

function highlightDoubleQuoted(raw: string): string {
  let out = '<span class="hljs-string">';
  let i = 0;
  let buf = "";
  const flush = () => {
    if (buf) {
      out += escapeHtml(buf);
      buf = "";
    }
  };
  while (i < raw.length) {
    const ch = raw[i];
    if (ch === "\\" && i + 1 < raw.length) {
      buf += raw.slice(i, i + 2);
      i += 2;
      continue;
    }
    if (ch === "$" && i + 1 < raw.length) {
      if (raw[i + 1] === "{") {
        const end = raw.indexOf("}", i + 2);
        if (end !== -1) {
          flush();
          out += span("sh-var", raw.slice(i, end + 1));
          i = end + 1;
          continue;
        }
      } else if (/[A-Za-z_0-9?@*#$!-]/.test(raw[i + 1])) {
        let j = i + 2;
        if (/[A-Za-z_]/.test(raw[i + 1])) {
          while (j < raw.length && /[A-Za-z0-9_]/.test(raw[j])) j++;
        }
        flush();
        out += span("sh-var", raw.slice(i, j));
        i = j;
        continue;
      }
    }
    buf += ch;
    i++;
  }
  flush();
  out += "</span>";
  return out;
}

function highlightShell(code: string, depth = 0): string {
  let out = "";
  let i = 0;
  let expectCommand = true;
  let currentCmd = "";
  let nextIsSubshellScript = false;
  const n = code.length;

  while (i < n) {
    const ch = code[i];

    if (ch === " " || ch === "\t" || ch === "\r" || ch === "\n") {
      let j = i + 1;
      while (j < n && (code[j] === " " || code[j] === "\t" || code[j] === "\r" || code[j] === "\n")) {
        j++;
      }
      const ws = code.slice(i, j);
      if (ws.includes("\n")) {
        expectCommand = true;
        currentCmd = "";
        nextIsSubshellScript = false;
      }
      out += escapeHtml(ws);
      i = j;
      continue;
    }

    if (ch === "#") {
      const nl = code.indexOf("\n", i);
      const end = nl === -1 ? n : nl;
      out += span("hljs-comment", code.slice(i, end));
      i = end;
      continue;
    }

    if (ch === "\\" && code[i + 1] === "\n") {
      out += span("sh-op", "\\") + "\n";
      i += 2;
      continue;
    }

    if (ch === "$" && code[i + 1] === "(") {
      out += span("sh-op", "$(");
      expectCommand = true;
      currentCmd = "";
      nextIsSubshellScript = false;
      i += 2;
      continue;
    }

    if (
      (ch === "&" && code[i + 1] === "&") ||
      (ch === "|" && code[i + 1] === "|") ||
      (ch === ">" && code[i + 1] === ">") ||
      (ch === "<" && code[i + 1] === "<")
    ) {
      const op = code.slice(i, i + 2);
      out += span("sh-op", op);
      if (op === "&&" || op === "||") {
        expectCommand = true;
        currentCmd = "";
        nextIsSubshellScript = false;
      }
      i += 2;
      continue;
    }
    if (
      ch === "|" ||
      ch === ";" ||
      ch === "&" ||
      ch === "(" ||
      ch === ")" ||
      ch === ">" ||
      ch === "<"
    ) {
      out += span("sh-op", ch);
      if (ch === "|" || ch === ";" || ch === "&" || ch === "(" || ch === ")") {
        expectCommand = true;
        currentCmd = "";
        nextIsSubshellScript = false;
      }
      i++;
      continue;
    }

    // File-descriptor redirections like 2>&1
    const fdRedir = /^[0-9]+>[>&][0-9]*/.exec(code.slice(i));
    if (fdRedir) {
      out += span("sh-op", fdRedir[0]);
      i += fdRedir[0].length;
      continue;
    }

    if (ch === "'") {
      const end = code.indexOf("'", i + 1);
      const stop = end === -1 ? n : end + 1;
      const raw = code.slice(i, stop);
      if (nextIsSubshellScript && depth < 2 && end !== -1) {
        const inner = raw.slice(1, -1);
        out += span("sh-op", "'") + highlightShell(inner, depth + 1) + span("sh-op", "'");
        nextIsSubshellScript = false;
      } else {
        out += span("hljs-string", raw);
      }
      expectCommand = false;
      i = stop;
      continue;
    }

    if (ch === '"') {
      let j = i + 1;
      while (j < n) {
        if (code[j] === "\\" && j + 1 < n) {
          j += 2;
          continue;
        }
        if (code[j] === '"') {
          j++;
          break;
        }
        j++;
      }
      const raw = code.slice(i, j);
      if (nextIsSubshellScript && depth < 2 && raw.endsWith('"') && raw.length >= 2) {
        const inner = raw.slice(1, -1);
        out += span("sh-op", '"') + highlightShell(inner, depth + 1) + span("sh-op", '"');
        nextIsSubshellScript = false;
      } else {
        out += highlightDoubleQuoted(raw);
      }
      expectCommand = false;
      i = j;
      continue;
    }

    if (ch === "$" && i + 1 < n) {
      if (code[i + 1] === "{") {
        const end = code.indexOf("}", i + 2);
        if (end !== -1) {
          out += span("sh-var", code.slice(i, end + 1));
          expectCommand = false;
          i = end + 1;
          continue;
        }
      } else if (/[A-Za-z_0-9?@*#$!-]/.test(code[i + 1])) {
        let j = i + 2;
        if (/[A-Za-z_]/.test(code[i + 1])) {
          while (j < n && /[A-Za-z0-9_]/.test(code[j])) j++;
        }
        out += span("sh-var", code.slice(i, j));
        expectCommand = false;
        i = j;
        continue;
      }
    }

    if (expectCommand || currentCmd === "export" || currentCmd === "local" || currentCmd === "env") {
      const envMatch = /^([A-Za-z_][A-Za-z0-9_]*)=/.exec(code.slice(i));
      if (envMatch) {
        out += span("sh-env", envMatch[1]) + span("sh-op", "=");
        i += envMatch[0].length;
        // Keep expectCommand unchanged so leading NAME=val prefixes still highlight the command
        if (i < n && code[i] === '"') {
          let j = i + 1;
          while (j < n) {
            if (code[j] === "\\" && j + 1 < n) {
              j += 2;
              continue;
            }
            if (code[j] === '"') {
              j++;
              break;
            }
            j++;
          }
          out += highlightDoubleQuoted(code.slice(i, j));
          i = j;
        } else if (i < n && code[i] === "'") {
          const end = code.indexOf("'", i + 1);
          const stop = end === -1 ? n : end + 1;
          out += span("hljs-string", code.slice(i, stop));
          i = stop;
        } else {
          let j = i;
          while (j < n && !/[\s|;&()<>]/.test(code[j])) j++;
          const val = code.slice(i, j);
          if (/^-?\d+(\.\d+)?$/.test(val)) {
            out += span("hljs-number", val);
          } else {
            out += escapeHtml(val);
          }
          i = j;
        }
        continue;
      }
    }

    let j = i;
    while (j < n && !/[\s|;&()<>'"]/.test(code[j])) {
      if (code[j] === "\\" && j + 1 < n) {
        j += 2;
        continue;
      }
      j++;
    }
    const word = code.slice(i, j);
    if (SHELL_KEYWORDS.has(word)) {
      out += span("hljs-keyword", word);
      if (word === "then" || word === "else" || word === "do") {
        expectCommand = true;
        currentCmd = "";
      } else {
        expectCommand = false;
        currentCmd = word;
      }
    } else if (expectCommand) {
      out += span("sh-cmd", word);
      const base = word.split("/").pop() || word;
      currentCmd = base;
      expectCommand = SHELL_COMMAND_WRAPPERS.has(base);
    } else if (/^--?[A-Za-z0-9][A-Za-z0-9_-]*(=.*)?$/.test(word)) {
      const eqIdx = word.indexOf("=");
      if (eqIdx > 0) {
        out +=
          span("sh-flag", word.slice(0, eqIdx)) +
          span("sh-op", "=") +
          escapeHtml(word.slice(eqIdx + 1));
      } else {
        out += span("sh-flag", word);
      }
      if (SUBSHELL_CMD_NAMES.has(currentCmd) && /^-[A-Za-z]*c$/.test(word)) {
        nextIsSubshellScript = true;
      }
    } else if (/^-?\d+(\.\d+)?$/.test(word)) {
      out += span("hljs-number", word);
    } else {
      out += escapeHtml(word);
    }
    i = j;
  }

  return out;
}

export function highlightCode(code: string, language?: string | null): string | null {
  const lang = language?.toLowerCase();
  if (!lang || code.length > MAX_HIGHLIGHT_CHARS) {
    return null;
  }
  if (SHELL_LANGS.has(lang)) {
    return highlightShell(code);
  }
  if (!hljs.getLanguage(lang)) {
    return null;
  }
  try {
    return hljs.highlight(code, { language: lang, ignoreIllegals: true }).value;
  } catch {
    return null;
  }
}

/**
 * Highlights an array of lines together (preserving multi-line comments/strings)
 * and balances `<span ...>` tags across line boundaries so each line can render
 * independently beside a line-number gutter.
 */
export function highlightCodeLines(
  lines: string[],
  language?: string | null
): string[] | null {
  if (lines.length === 0) return [];
  const joined = lines.join("\n");
  const html = highlightCode(joined, language);
  if (html === null) return null;

  const rawLines = html.split("\n");
  const result: string[] = [];
  const openTags: string[] = [];
  const tagRe = /<\/?span\b[^>]*>/g;

  for (const rawLine of rawLines) {
    const prefix = openTags.join("");
    let match: RegExpExecArray | null;
    tagRe.lastIndex = 0;
    while ((match = tagRe.exec(rawLine)) !== null) {
      const tag = match[0];
      if (tag.startsWith("</")) {
        openTags.pop();
      } else {
        openTags.push(tag);
      }
    }
    const suffix = "</span>".repeat(openTags.length);
    result.push(`${prefix}${rawLine}${suffix}`);
  }
  return result;
}
