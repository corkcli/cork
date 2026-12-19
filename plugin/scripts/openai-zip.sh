#!/bin/sh
# The plugin as OpenAI's plugin portal (ChatGPT and Codex) takes it: the
# ChatGPT listing (scripts/listing_plugin.py chatgpt), zipped. No hooks
# and no bin/ (the portal refuses plugins that carry hooks), the Codex
# manifest with the listing fields, the skills worded for any agent, and the
# icon. Cork's MCP server comes with it (.mcp.json, the remote server), and
# its setup skill installs Cork's hooks on the user's machine from there.
#   scripts/openai-zip.sh [out.zip]
set -e
cd "$(dirname "$0")/.."
version=$(python3 -c "import json;print(json.load(open('.codex-plugin/plugin.json'))['version'])")
out="${1:-$HOME/Desktop/cork-plugin-chatgpt-$version.zip}"
case "$out" in /*) ;; *) out="$PWD/$out" ;; esac
work=$(mktemp -d)
python3 ../scripts/listing_plugin.py chatgpt "$work/cork" >/dev/null
rm -f "$out"
(cd "$work" && zip -qr "$out" cork)
rm -rf "$work"
echo "$out"
