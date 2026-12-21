#!/usr/bin/env bash
# Validate or bump SemVer across all bob manifests and Cargo lockfiles.
#
# Usage:
#   .github/scripts/release.sh --check [vX.Y.Z[-prerelease]]
#   .github/scripts/release.sh <X.Y.Z[-prerelease]>
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

usage() {
  cat <<'EOF'
Usage:
  .github/scripts/release.sh --check [vX.Y.Z[-prerelease]]
  .github/scripts/release.sh <X.Y.Z[-prerelease]>

Examples:
  .github/scripts/release.sh --check
  .github/scripts/release.sh --check v0.2.0
  .github/scripts/release.sh 0.2.1
EOF
}

if [[ $# -lt 1 || "$1" == "-h" || "$1" == "--help" ]]; then
  usage
  exit 0
fi

if [[ "$1" == "--check" ]]; then
  EXPECTED="${2:-}"
  python3 - "$EXPECTED" <<'PY'
import json
import re
import sys
from pathlib import Path

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)

def read_toml_section_version(path: Path, section: str) -> str:
    in_section = False
    for line in path.read_text(encoding="utf-8").splitlines():
        stripped = line.strip()
        if stripped.startswith("["):
            in_section = stripped == f"[{section}]"
            continue
        if in_section:
            m = re.match(r'^version\s*=\s*"([^"]+)"', stripped)
            if m:
                return m.group(1)
    raise SystemExit(f"error: could not find version under [{section}] in {path}")

def read_json_version(path: Path) -> str:
    data = json.loads(path.read_text(encoding="utf-8"))
    ver = data.get("version")
    if not isinstance(ver, str):
        raise SystemExit(f"error: missing string version in {path}")
    return ver

manifests = {
    "Cargo.toml [workspace.package]": read_toml_section_version(Path("Cargo.toml"), "workspace.package"),
    "apps/desktop/src-tauri/Cargo.toml": read_toml_section_version(Path("apps/desktop/src-tauri/Cargo.toml"), "package"),
    "apps/mobile/src-tauri/Cargo.toml": read_toml_section_version(Path("apps/mobile/src-tauri/Cargo.toml"), "package"),
    "apps/desktop/package.json": read_json_version(Path("apps/desktop/package.json")),
    "apps/desktop/src-tauri/tauri.conf.json": read_json_version(Path("apps/desktop/src-tauri/tauri.conf.json")),
    "apps/mobile/package.json": read_json_version(Path("apps/mobile/package.json")),
    "apps/mobile/src-tauri/tauri.conf.json": read_json_version(Path("apps/mobile/src-tauri/tauri.conf.json")),
}

versions = set(manifests.values())
if len(versions) != 1:
    print("error: version mismatch across manifests:", file=sys.stderr)
    for name, ver in manifests.items():
        print(f"  {name}: {ver}", file=sys.stderr)
    raise SystemExit(1)

version = next(iter(versions))
if not SEMVER_RE.match(version):
    raise SystemExit(f"error: manifest version '{version}' is not valid SemVer")

expected_raw = sys.argv[1]
if expected_raw:
    expected = expected_raw[1:] if expected_raw.startswith("v") else expected_raw
    if not SEMVER_RE.match(expected):
        raise SystemExit(f"error: expected tag/version '{expected_raw}' is not valid SemVer")
    if version != expected:
        raise SystemExit(
            f"error: manifests are at '{version}', expected '{expected}' (from '{expected_raw}')"
        )

print(f"ok: all 7 manifests match SemVer {version}")
PY
  exit 0
fi

NEW_VERSION="${1#v}"
python3 - "$NEW_VERSION" <<'PY'
import json
import re
import sys
from pathlib import Path

SEMVER_RE = re.compile(
    r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$"
)

new_ver = sys.argv[1]
if not SEMVER_RE.match(new_ver):
    raise SystemExit(f"error: '{new_ver}' is not valid SemVer (expected X.Y.Z or X.Y.Z-prerelease)")

def update_toml_section_version(path: Path, section: str) -> None:
    lines = path.read_text(encoding="utf-8").splitlines(keepends=True)
    in_section = False
    updated = False
    out = []
    for line in lines:
        stripped = line.strip()
        if stripped.startswith("["):
            in_section = stripped == f"[{section}]"
        elif in_section and not updated:
            new_line, n = re.subn(
                r'^(version\s*=\s*")[^"]+(")',
                rf'\g<1>{new_ver}\g<2>',
                line,
                count=1,
            )
            if n:
                line = new_line
                updated = True
        out.append(line)
    if not updated:
        raise SystemExit(f"error: failed to update version under [{section}] in {path}")
    path.write_text("".join(out), encoding="utf-8")

def update_json_version(path: Path) -> None:
    text = path.read_text(encoding="utf-8")
    # Preserve exact formatting and key ordering.
    new_text, n = re.subn(
        r'("version"\s*:\s*")[^"]+(")',
        rf'\g<1>{new_ver}\g<2>',
        text,
        count=1,
    )
    if n != 1:
        raise SystemExit(f"error: failed to update top-level version in {path}")
    # Sanity-check resulting JSON.
    parsed = json.loads(new_text)
    assert parsed["version"] == new_ver
    path.write_text(new_text, encoding="utf-8")

update_toml_section_version(Path("Cargo.toml"), "workspace.package")
update_toml_section_version(Path("apps/desktop/src-tauri/Cargo.toml"), "package")
update_toml_section_version(Path("apps/mobile/src-tauri/Cargo.toml"), "package")
update_json_version(Path("apps/desktop/package.json"))
update_json_version(Path("apps/desktop/src-tauri/tauri.conf.json"))
update_json_version(Path("apps/mobile/package.json"))
update_json_version(Path("apps/mobile/src-tauri/tauri.conf.json"))
PY

echo "Syncing Cargo lockfiles..."
cargo metadata --format-version 1 >/dev/null
cargo metadata --format-version 1 --manifest-path apps/desktop/src-tauri/Cargo.toml >/dev/null
cargo metadata --format-version 1 --manifest-path apps/mobile/src-tauri/Cargo.toml >/dev/null

"$0" --check "v${NEW_VERSION}"

cat <<EOF

Next steps to publish v${NEW_VERSION}:
  1. Inspect changes:  git diff
  2. Commit bump:      git add -u && git commit -m "Release v${NEW_VERSION}"
  3. Tag & push:       git tag -a v${NEW_VERSION} -m "Release v${NEW_VERSION}" && git push origin main v${NEW_VERSION}
EOF
