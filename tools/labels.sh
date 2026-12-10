#!/bin/bash
# Sets up the issue labels of the public repository (golfista/weener). Safe to run again: existing
# labels are updated, nothing is deleted. The issue forms in .github/ISSUE_TEMPLATE add "bug",
# "feature request", "question" and "needs triage" by themselves; the rest are set by hand.
set -euo pipefail
repo="${1:-golfista/weener}"
l() { gh label create "$1" -R "$repo" --color "$2" --description "$3" --force >/dev/null; echo "  $1"; }

# GitHub's default "enhancement" becomes "feature request" (keeps the issues that have it)
if gh label list -R "$repo" --json name -q '.[].name' | grep -qx "enhancement"; then
  gh label edit "enhancement" -R "$repo" --name "feature request" >/dev/null
fi

echo "type"
l "bug"               d73a4a "something isn't working"
l "feature request"   a2eeef "an idea for weener"
l "question"          d876e3 "a question, not a bug"
l "documentation"     0075ca "readme, docs or the website"

echo "priority"
l "critical"          b60205 "breaks steam, games, saves or sign-ins; fixed first"
l "high priority"     d93f0b "a main feature doesn't work"
l "low priority"      c5def5 "small, cosmetic, or has an easy workaround"

echo "status"
l "needs triage"      ededed "new, not looked at yet"
l "needs info"        fbca04 "waiting for the reporter: logs, steps, version"
l "confirmed"         0e8a16 "reproduced, it's real"
l "working on it"     1d76db "being fixed or built right now"
l "patched"           5319e7 "fixed in the code, comes with the next release"
l "released"          006b75 "the fix or feature is in a published release"
l "can't reproduce"   bfd4f2 "couldn't make it happen"
l "duplicate"         cfd3d7 "already reported"
l "wontfix"           ffffff "won't be done"
l "invalid"           e4e669 "not a weener problem, or not real"
l "blame tim"         000000 "epic's side is broken and weener can't fix it"

echo "area"
l "area: library"     f9d0c4 "library, game page, artwork"
l "area: downloads"   f9d0c4 "installs, downloads, updates, storage"
l "area: launching"   f9d0c4 "playing, cloud saves, prerequisites"
l "area: accounts"    f9d0c4 "epic accounts and sign-in"
l "area: social"      f9d0c4 "epic friends, status, chat, parties"
l "area: big picture" f9d0c4 "big picture and steam deck"
l "area: installer"   f9d0c4 "setup, uninstall, self-update"

echo "contributors"
l "good first issue"  7057ff "good for a first contribution"
l "help wanted"       008672 "help from contributors welcome"
l "accessibility"     f143ab "a barrier for people with disabilities"
