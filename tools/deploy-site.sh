#!/bin/bash
# Deploys the landing page (docs/index.html, docs/media) to weener.cantv.us (the Cloudflare Worker in
# site/, Workers static assets). Builds in %LOCALAPPDATA%\weener-build\site-deploy, outside Dropbox.
# tools/publish-public.sh runs it after each publish.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
out="${LOCALAPPDATA:-$HOME/.cache}/weener-build/site-deploy"
mkdir -p "$out"
rm -rf "$out/src" "$out/public"
cp -r "$root/site/src" "$root/site/wrangler.jsonc" "$out/"
mkdir -p "$out/public"
cp "$root/docs/index.html" "$out/public/"
cp -r "$root/docs/media" "$out/public/"
cd "$out"
[ -d node_modules/wrangler ] || npm install --no-audit --no-fund --silent wrangler@^4 typescript@^5 @cloudflare/workers-types@^5 >/dev/null
npx wrangler deploy 2>&1 | grep -E "Deployed|Uploaded|rror" || true
