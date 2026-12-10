#!/bin/bash
# Publishes the private workspace (golfista/weener-dev) to the public repository (golfista/weener)
# as ONE new commit on its main: the public repo never gets the workspace's history (user,
# 2026-12-10: "keep main public for the people to see"; the old history has machine notes).
#
#   tools/publish-public.sh "what changed"
#
# The commit has exactly the files of this repository's HEAD (git's index: CLAUDE.md is the short
# public one, the long local copy is never committed). Nothing is pushed when nothing changed.
set -euo pipefail
msg="${1:?usage: tools/publish-public.sh \"what changed\"}"
url="https://github.com/golfista/weener.git"
git remote get-url public >/dev/null 2>&1 || git remote add public "$url"
[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "commit your changes first"; exit 1; }
git fetch -q public main 2>/dev/null || true
parent="$(git rev-parse -q --verify refs/remotes/public/main || true)"
tree="$(git rev-parse 'HEAD^{tree}')"
if [ -n "$parent" ] && [ "$(git rev-parse "$parent^{tree}")" = "$tree" ]; then
  echo "public main already has these files"
  exit 0
fi
export GIT_AUTHOR_NAME="golfista" GIT_AUTHOR_EMAIL="64872696+golfista@users.noreply.github.com"
export GIT_COMMITTER_NAME="$GIT_AUTHOR_NAME" GIT_COMMITTER_EMAIL="$GIT_AUTHOR_EMAIL"
commit="$(git commit-tree "$tree" ${parent:+-p "$parent"} -m "$msg")"
git push -q public "$commit:refs/heads/main"
echo "published $(git rev-parse --short "$commit") to $url"
