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
cp "$root/docs/index.html" "$root/docs/robots.txt" "$root/docs/sitemap.xml" "$out/public/"
# search engines: the IndexNow key file (32 hex characters, tools/indexnow.sh)
cp "$root"/docs/[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]*.txt "$out/public/" 2>/dev/null || true
cp -r "$root/docs/media" "$out/public/"
cd "$out"
[ -d node_modules/wrangler ] || npm install --no-audit --no-fund --silent wrangler@^4 typescript@^5 @cloudflare/workers-types@^5 >/dev/null
npx wrangler deploy 2>&1 | grep -E "Deployed|Uploaded|rror" || true
