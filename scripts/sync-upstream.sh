#!/usr/bin/env bash
set -euo pipefail

# Merge the official NiceDB main into this fork without rewriting history.
UPSTREAM_URL='git@github.com:maxib0n/NiceDB.git'
PUSH=1
case "${1:-}" in
  '') ;;
  --no-push) PUSH=0 ;;
  -h|--help) echo 'Usage: bash scripts/sync-upstream.sh [--no-push]'; exit 0 ;;
  *) echo "Unknown argument: $1" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { echo 'Too many arguments' >&2; exit 2; }

die() { echo "Error: $*" >&2; exit 1; }
repo_matches() {
  local url
  url=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')
  case "$url" in
    "git@github.com:$2"|"git@github.com:$2.git"|"https://github.com/$2"|"https://github.com/$2.git"|"ssh://git@github.com/$2"|"ssh://git@github.com/$2.git") return 0 ;;
    *) return 1 ;;
  esac
}

cd "$(dirname "$0")/.."
cd "$(git rev-parse --show-toplevel)"
origin_url=$(git config --get-all remote.origin.url) || die 'Missing origin remote.'
repo_matches "$origin_url" caption-dylan/nicedb || die 'origin is not caption-dylan/NiceDB (or has multiple URLs).'
push_url=$(git config --get-all remote.origin.pushurl || true)
repo_matches "${push_url:-$origin_url}" caption-dylan/nicedb || die 'Unexpected origin push URL.'
for state in MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD rebase-merge rebase-apply sequencer; do
  [[ ! -e "$(git rev-parse --git-path "$state")" ]] || die "Finish the existing Git operation ($state) first."
done
[[ -z "$(git status --porcelain --untracked-files=all)" ]] || die 'Commit or stash local changes first.'

if git remote | grep -qx upstream; then
  upstream_url=$(git config --get-all remote.upstream.url) || die 'Missing upstream URL.'
  repo_matches "$upstream_url" maxib0n/nicedb || die 'Existing upstream is not maxib0n/NiceDB; refusing to replace it.'
else
  git remote add upstream "$UPSTREAM_URL"
fi

git fetch --no-tags origin refs/heads/main:refs/remotes/origin/main
git fetch --no-tags upstream refs/heads/main:refs/remotes/upstream/main
if git show-ref --verify --quiet refs/heads/main; then
  git checkout main
else
  git checkout -b main --track origin/main
fi
git merge --ff-only refs/remotes/origin/main || die 'Local and origin/main have diverged; reconcile them manually.'
if ! git merge --no-edit refs/remotes/upstream/main; then
  echo 'Upstream merge failed. No push was attempted.' >&2
  echo 'If conflicts exist, resolve them and commit, or run git merge --abort.' >&2
  exit 1
fi
if [[ "$PUSH" == 1 ]]; then
  git push origin refs/heads/main:refs/heads/main
  echo 'Sync complete: upstream/main merged and origin/main updated.'
else
  echo 'Local merge complete. No push performed.'
fi
