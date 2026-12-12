#!/bin/bash
# Tells the IndexNow search engines (Bing, Yandex, Naver, Seznam, Yep) that weener.cantv.us changed,
# so they crawl it again. The key is the file docs/<key>.txt, served at the site's root
# (tools/deploy-site.sh copies it). Google doesn't take IndexNow: it reads docs/sitemap.xml once the
# site is added in Google Search Console. Run after deploying: tools/indexnow.sh
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
keyfile="$(ls "$root"/docs/ | grep -E '^[0-9a-f]{32}\.txt$' | head -1)"
key="${keyfile%.txt}"
curl -s -o /dev/null -w "indexnow: HTTP %{http_code}\n" -X POST https://api.indexnow.org/indexnow \
  -H 'Content-Type: application/json; charset=utf-8' \
  -d "{\"host\":\"weener.cantv.us\",\"key\":\"$key\",\"keyLocation\":\"https://weener.cantv.us/$keyfile\",\"urlList\":[\"https://weener.cantv.us/\"]}"
