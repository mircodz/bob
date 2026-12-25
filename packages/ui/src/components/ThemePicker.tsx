import { Check, Palette as PaletteIcon } from "lucide-react";
import { themes, type Palette, type ThemeId } from "../utils/themes";

function WorkspacePreview({ palette }: { palette: Palette }) {
  return (
    <svg data-theme={palette} viewBox="0 0 200 88" fill="none" aria-hidden="true">
      <rect width="200" height="88" fill="var(--bg-canvas)" />
      <rect width="51" height="88" fill="var(--bg-rail)" />
      <path d="M51 0V88" stroke="var(--border)" />
      <g fill="var(--text-3)">
        <circle cx="9" cy="8" r="2" />
        <circle cx="16" cy="8" r="2" />
        <circle cx="23" cy="8" r="2" />
        <rect x="6" y="19" width="25" height="3" rx="1.5" />
        <rect x="6" y="27" width="39" height="12" rx="3" fill="var(--bg-active)" />
        <rect x="10" y="32" width="26" height="2.5" rx="1.25" fill="var(--accent-text)" />
        <path d="M11 46h22m-22 9h27m-27 9h17" stroke="var(--text-3)" strokeWidth="2.5" strokeLinecap="round" opacity=".65" />
      </g>
      <rect x="122" y="9" width="63" height="14" rx="5" fill="var(--user-bubble-bg)" />
      <rect x="129" y="14.5" width="49" height="3" rx="1.5" fill="var(--text-2)" />
      <path d="M67 32h89m-89 7h54" stroke="var(--text)" strokeWidth="3" strokeLinecap="round" opacity=".8" />
      <rect x="65" y="46" width="82" height="11" rx="3" fill="var(--bg-surface)" />
      <circle cx="72" cy="51.5" r="2" fill="var(--green)" />
      <path d="M79 51.5h17m6 0h35" stroke="var(--text-2)" strokeWidth="2.5" strokeLinecap="round" />
      <rect x="62" y="64" width="126" height="18" rx="5" fill="var(--bg-elevated)" stroke="var(--border)" />
      <path d="M69 73h35" stroke="var(--text-3)" strokeWidth="2.5" strokeLinecap="round" />
      <circle cx="179" cy="73" r="6" fill="var(--accent)" />
      <path d="M179 76v-6m-2.5 2.5 2.5-2.5 2.5 2.5" stroke="var(--accent-fg)" strokeWidth="1.2" strokeLinecap="round" />
    </svg>
  );
}

export function ThemePicker({ theme, onChange }: { theme: ThemeId; onChange: (id: ThemeId) => void }) {
  return (
    <div className="settings-section">
      <div className="settings-section-title"><PaletteIcon size={13} /> Appearance</div>
      <div className="theme-grid" role="radiogroup" aria-label="Theme">
        {themes.map(({ id, name, detail }) => (
          <label className="theme-choice" key={id}>
            <input type="radio" name="theme" value={id} checked={theme === id} onChange={() => onChange(id)} />
            <span className="theme-card">
              <span className="theme-preview">
                {id === "system" ? (
                  <><WorkspacePreview palette="light" /><WorkspacePreview palette="dark" /></>
                ) : <WorkspacePreview palette={id} />}
              </span>
              <span className="theme-caption">
                <span>{name}<small>{detail}</small></span>
                {theme === id && <Check size={15} strokeWidth={2.5} aria-hidden="true" />}
              </span>
            </span>
          </label>
        ))}
      </div>
    </div>
  );
}
