#!/usr/bin/env bash
# integration-shards.sh check | matrix
# The shards of ci.yml's integration job, from .github/integration-shards.json (spec §19).
#   check   fails unless every ignored test is in exactly one shard or skipped with a
#           reason, and every name there is an ignored test. A filter that matches no
#           test passes, so a missing or misspelt name would otherwise go unnoticed.
#   matrix  prints the job's matrix: one entry per shard, its tests space-separated.
set -euo pipefail

plan=.github/integration-shards.json

case ${1:-} in
check)
  ignored=$(cargo test --locked -- --ignored --list 2>/dev/null | sed -n 's/: test$//p' | sort)
  planned=$(jq -r '.shards[][], (.skipped | keys[])' "$plan" | sort)
  status=0
  if jq -e '.shards | length == 0 or any(length == 0)' "$plan" >/dev/null; then
    echo "::error::$plan has an empty shard, which would run every ignored test."
    status=1
  fi
  if jq -e '.skipped | any(length == 0)' "$plan" >/dev/null; then
    echo "::error::$plan skips a test without a reason."
    status=1
  fi
  while read -r name; do
    [ -n "$name" ] && echo "::error::$name is planned more than once in $plan." && status=1
  done < <(uniq -d <<<"$planned")
  while read -r name; do
    [ -n "$name" ] && echo "::error::The ignored test $name is in no shard of $plan; add it to one." && status=1
  done < <(comm -23 <(echo "$ignored") <(uniq <<<"$planned"))
  while read -r name; do
    [ -n "$name" ] && echo "::error::$plan names $name, which isn't an ignored test." && status=1
  done < <(comm -13 <(echo "$ignored") <(uniq <<<"$planned"))
  exit "$status"
  ;;
matrix)
  jq -c '[.shards | to_entries[] | {shard: (.key + 1), tests: (.value | join(" "))}]' "$plan"
  ;;
*)
  echo "usage: $0 check | matrix" >&2
  exit 2
  ;;
esac
