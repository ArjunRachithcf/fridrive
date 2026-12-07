#!/usr/bin/env bash
# Every 10 s, looks for an Agent or test binary (a program under
# target/debug/) spinning above 80% CPU. One that does so on WATCHDOG_CHECKS
# checks in a row (default 18, three minutes: in passing runs the store,
# catalog, vault and sync test binaries each run hot for up to about a
# minute) is recorded, with a 3 s stack sample, in a new comment on
# WATCHDOG_ISSUE, then killed so the runner survives (macOS diagnosis, #7).
# Nothing goes over the network unless it fires.
checks=${WATCHDOG_CHECKS:-18}
dir=$(mktemp -d)
api="https://api.github.com/repos/$GITHUB_REPOSITORY"

report() {
  local pid=$1
  echo "watchdog: pid $pid above 80% CPU on $checks checks in a row, run $GITHUB_RUN_ID attempt $GITHUB_RUN_ATTEMPT, job $GITHUB_JOB, $(date -u +%H:%M:%S)"
  echo
  echo '```'
  echo "command:"
  ps -o pid=,ppid=,pcpu=,rss=,etime=,command= -p "$pid" | cut -c1-400
  echo "FRIDRIVE_* environment:"
  ps -E -ww -o command= -p "$pid" 2> /dev/null | tr ' ' '\n' | grep '^FRIDRIVE_' | cut -c1-200
  echo "test binaries (pid, ppid, elapsed, command):"
  ps -Ao pid,ppid,etime,command | grep -E '[t]arget/debug/(deps|build)/[^ ]*-[0-9a-f]{16}( |$)' |
    awk '{ n = split($4, p, "/"); $4 = p[n]; print }' | cut -c1-200
  echo "uptime: $(uptime)"
  echo "sample $pid 3:"
  if sample "$pid" 3 -file "$dir/sample.txt" > /dev/null 2>&1; then
    sed -n '/^Call graph:/,$p' "$dir/sample.txt" | head -150 | sed 's|/Users/runner/work/fridrive/fridrive/||g' | cut -c1-200
  else
    echo "(sample failed)"
  fi
  echo '```'
}

while true; do
  ps -Ao pid=,pcpu=,command= | awk '$2 > 80 && $3 ~ /\/target\/debug\// { print $1 }' > "$dir/hot"
  for f in "$dir"/count.*; do
    [ -e "$f" ] || continue
    grep -qx "${f##*.}" "$dir/hot" || rm -f "$f"
  done
  while read -r pid; do
    c=$(($(cat "$dir/count.$pid" 2> /dev/null || echo 0) + 1))
    echo $c > "$dir/count.$pid"
    if [ "$c" -ge "$checks" ]; then
      report "$pid" > "$dir/report.txt" 2>&1
      cat "$dir/report.txt"
      kill -9 "$pid" 2> /dev/null
      rm -f "$dir/count.$pid"
      if [ -n "$WATCHDOG_ISSUE" ] && [ -n "$GH_TOKEN" ]; then
        jq -Rs '{body: .}' "$dir/report.txt" > "$dir/body.json"
        curl -s -o /dev/null --max-time 20 -X POST -H "Authorization: Bearer $GH_TOKEN" \
          -H "Accept: application/vnd.github+json" \
          "$api/issues/$WATCHDOG_ISSUE/comments" -d @"$dir/body.json"
      fi
    fi
  done < "$dir/hot"
  sleep 10
done
