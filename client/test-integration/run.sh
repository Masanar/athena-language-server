#!/bin/bash
# Runs index.js inside the installed VS Code, with a throwaway profile, on a copy of the test
# project in fixture/ (or on WORKSPACE when given; the test then needs the same names).
# Usage: test-integration/run.sh [WORKSPACE [FILE-IN-WORKSPACE]]
# Needs client/out/main.js (npm run esbuild) and client/server/athena-language-server.
# VSCodeVim, if installed, is copied into the throwaway profile so `gd` is tested through it.
# With ATHENA_HOME set, the checks of library loads and of the athena executable run too.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
client="$(dirname "$here")"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
if [ -n "${1:-}" ]; then
    ws="$(cd "$1" && pwd)"
else
    # A copy, since the test writes a file in the workspace.
    cp -r "$here/fixture" "$tmp/fixture"
    ws="$tmp/fixture"
    # The project documents of the test project, as a user would configure them.
    mkdir -p "$tmp/user/User"
    cat > "$tmp/user/User/settings.json" <<'JSON'
{
    "athena.trust.assumptionsFile": "notes/assumptions.md",
    "athena.contract.file": "docs/contract.md"
}
JSON
fi
mkdir -p "$tmp/exts"
for v in "$HOME"/.vscode/extensions/vscodevim.vim-*; do
    [ -d "$v" ] && cp -r "$v" "$tmp/exts/"
done
export ATHENA_TEST_OUT="$tmp/results.json"
export ATHENA_TEST_FILE="${2:-token.ath}"
status=0
code --new-window --wait --disable-workspace-trust \
    --user-data-dir "$tmp/user" --extensions-dir "$tmp/exts" \
    --extensionDevelopmentPath="$client" --extensionTestsPath="$here/index.js" \
    "$ws" >"$tmp/log.txt" 2>&1 || status=$?
if [ -f "$ATHENA_TEST_OUT" ]; then
    python3 -c 'import json,sys
for r in json.load(open(sys.argv[1])):
    print(("ok   " if r["ok"] else "FAIL ") + r["name"].ljust(44) + " " + r["info"].replace("\n"," ")[:110])' "$ATHENA_TEST_OUT"
else
    echo "no results; VS Code log:"; tail -30 "$tmp/log.txt"
fi
exit $status
