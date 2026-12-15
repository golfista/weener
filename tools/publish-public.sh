#!/bin/bash
# Publishes the private workspace (golfista/weener-dev) to the public repository (golfista/weener)
# as ONE new commit on its main: the public repo never gets the workspace's history (user,
# 2026-12-10: "keep main public for the people to see"; the old history has machine notes).
#
#   tools/publish-public.sh "what changed"
#
# The commit has the files of this repository's HEAD (CLAUDE.md is the short public one, the long
# local copy is never committed), minus the private folders listed below (the stats service).
# Nothing is pushed when nothing changed.
set -euo pipefail
msg="${1:?usage: tools/publish-public.sh \"what changed\"}"
url="https://github.com/golfista/weener.git"
git remote get-url public >/dev/null 2>&1 || git remote add public "$url"
[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "commit your changes first"; exit 1; }
git fetch -q public main 2>/dev/null || true
parent="$(git rev-parse -q --verify refs/remotes/public/main || true)"
# Folders that stay private (user, 2026-12-10: "code for the server will be closed sourced"):
# the stats service lives only in weener-dev; so does the free games claimer add-on (user, 2026-12-13:
# "closed source and people need to opt in").
PRIVATE=(stats site claimer)
tmpindex="$(mktemp)"
trap 'rm -f "$tmpindex"' EXIT
GIT_INDEX_FILE="$tmpindex" git read-tree HEAD
for p in "${PRIVATE[@]}"; do GIT_INDEX_FILE="$tmpindex" git rm -r -q --cached --ignore-unmatch -- "$p"; done
tree="$(GIT_INDEX_FILE="$tmpindex" git write-tree)"
# Guard (review 2026-12-15, T1): what must never be public. CLAUDE.md in the published tree is the short public
# one (the long local notes sit in the working tree only, flagged skip-worktree), and no local notes,
# backups or hand-off files may be in it: refuse before anything is pushed.
claude_size="$(git cat-file -s "$tree:CLAUDE.md" 2>/dev/null || echo 0)"
if [ "$claude_size" -gt 1000 ]; then
  echo "refusing to publish: CLAUDE.md in HEAD is $claude_size bytes (the public one is under 1000); the long local notes were committed" >&2
  exit 1
fi
bad="$(GIT_INDEX_FILE="$tmpindex" git ls-files | grep -E '(^|/)(agents|\.handoff|\.serena)/|\.bak$|\.old-|(^|/)\.env' || true)"
if [ -n "$bad" ]; then
  echo "refusing to publish: these files must stay local:" >&2
  echo "$bad" >&2
  exit 1
fi
if [ -n "$parent" ] && [ "$(git rev-parse "$parent^{tree}")" = "$tree" ]; then
  echo "public main already has these files"
  exit 0
fi
export GIT_AUTHOR_NAME="golfista" GIT_AUTHOR_EMAIL="64872696+golfista@users.noreply.github.com"
export GIT_COMMITTER_NAME="$GIT_AUTHOR_NAME" GIT_COMMITTER_EMAIL="$GIT_AUTHOR_EMAIL"
commit="$(git commit-tree "$tree" ${parent:+-p "$parent"} -m "$msg")"
git push -q public "$commit:refs/heads/main"
echo "published $(git rev-parse --short "$commit") to $url"

# the landing page on weener.cantv.us follows the publish
bash "$(dirname "$0")/deploy-site.sh" || echo "site deploy failed (run tools/deploy-site.sh)"
