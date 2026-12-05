#!/usr/bin/env bash
# Lists or removes disposable FaceRecog worktree PostgreSQL containers.
#
# Usage:
#   bash scripts/prune-worktree-envs.sh           # list orphaned worktree containers
#   bash scripts/prune-worktree-envs.sh --drop    # remove orphaned worktree containers
#   bash scripts/prune-worktree-envs.sh --current # remove this linked worktree's container
#   bash scripts/prune-worktree-envs.sh --all     # remove all worktree containers
set -euo pipefail

mode="list"
case "${1:-}" in
  '') ;;
  --drop) mode="drop" ;;
  --current) mode="current" ;;
  --all) mode="all" ;;
  *)
    echo "Usage: bash scripts/prune-worktree-envs.sh [--drop|--current|--all]" >&2
    exit 2
    ;;
esac

if ! command -v docker >/dev/null 2>&1; then
  echo "Docker CLI not found." >&2
  exit 1
fi

if [[ "$mode" == "current" ]]; then
  worktree=$(git rev-parse --show-toplevel)
  main=$(git worktree list --porcelain | sed -n '1s/^worktree //p')
  if [[ "$worktree" == "$main" ]]; then
    echo "Refusing --current in the main checkout." >&2
    exit 1
  fi
  ids=$(docker ps -aq --filter "label=com.facerecog.worktree=true" --filter "label=com.facerecog.worktree.path=${worktree}")
  if [[ -z "$ids" ]]; then
    echo "No disposable container found for current worktree."
    exit 0
  fi
  while IFS= read -r id; do
    [[ -n "$id" ]] && docker rm -f "$id" >/dev/null
  done <<<"$ids"
  echo "Removed disposable container for current worktree."
  exit 0
fi

active_worktrees=$(git worktree list --porcelain | sed -n 's/^worktree //p')

targets=()
while IFS=$'\t' read -r name wt_path status; do
  [[ -n "$name" ]] || continue
  if [[ "$mode" == "all" ]] || ! grep -qxF "$wt_path" <<<"$active_worktrees"; then
    targets+=("${name}|${wt_path}|${status}")
  fi
done < <(docker ps -a --filter "label=com.facerecog.worktree=true" \
  --format '{{.Names}}\t{{.Label "com.facerecog.worktree.path"}}\t{{.Status}}')

if ((${#targets[@]} == 0)); then
  echo "No matching worktree containers found."
  exit 0
fi

for entry in "${targets[@]}"; do
  IFS='|' read -r name wt_path status <<<"$entry"
  echo "${name} (${status})"
done

if [[ "$mode" == "list" ]]; then
  echo "${#targets[@]} orphaned container(s). Rerun with --drop to remove them."
  exit 0
fi

for entry in "${targets[@]}"; do
  IFS='|' read -r name _ _ <<<"$entry"
  docker rm -f "$name" >/dev/null
  echo "Removed ${name}"
done
