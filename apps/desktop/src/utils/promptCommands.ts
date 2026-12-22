import type { PaletteAction } from "../components/CommandPalette";

export interface PromptCatalog {
  prompts: { name: string; description: string }[];
  diagnostics: string[];
}

export function promptActions(
  builtins: PaletteAction[],
  prompts: PromptCatalog["prompts"],
  fillDraft: (draft: string) => void
): PaletteAction[] {
  const taken = new Set(builtins.map((action) => action.slash?.toLowerCase()));
  const actions: PaletteAction[] = [];
  for (const { name, description } of prompts) {
    const slash = `/${name}`;
    if (taken.has(slash.toLowerCase())) continue;
    actions.push({
      id: `prompt:${name}`,
      slash,
      argHint: "[args]",
      label: name,
      description,
      category: "Prompt",
      run: () => fillDraft(`${slash} `),
    });
  }
  return actions;
}

export type ExpandPrompt = (text: string) => Promise<string>;
export type ExecuteSlashCommand = (
  raw: string,
  hasAttachments?: boolean
) => Promise<boolean | ExpandPrompt>;

export function promptExpansion(
  token: string,
  required: boolean,
  expand: (name: string, args: string) => Promise<string | null>
): ExpandPrompt {
  return async (text) => {
    const result = await expand(token.slice(1), text.slice(token.length).trim());
    if (result !== null) return result;
    if (required) {
      throw new Error(
        `Unknown command ${token}. Press Cmd/Ctrl+K or type / to see available commands.`
      );
    }
    return text;
  };
}
