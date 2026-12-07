#!/usr/bin/env bash
# Takes a reading of how loaded the machine is every 30 s and, when
# HEARTBEAT_ISSUE and GH_TOKEN are set, keeps the last 20 readings in one
# comment on that issue, edited in place, so they outlive a lost runner
# (macOS diagnosis, #7). Readings hold machine data only.
dir=$(mktemp -d)
api="https://api.github.com/repos/$GITHUB_REPOSITORY"
comment=""
n=0

# Counts the lines a command prints, giving up after 15 s ("?").
count() {
  "$@" > "$dir/out" 2> /dev/null &
  local pid=$!
  (sleep 15; kill $pid) > /dev/null 2>&1 &
  local guard=$!
  if wait $pid; then wc -l < "$dir/out" | tr -d ' '; else echo "?"; fi
  kill $guard 2> /dev/null
}

reading() {
  echo "--- reading $n at $(date -u +%H:%M:%S)"
  uptime
  if command -v memory_pressure > /dev/null; then
    memory_pressure -Q 2> /dev/null | tail -1
    vm_stat | sed -n '2,6p;/swap/p'
  else
    free -m
  fi
  echo "processes: $(ps -A | wc -l | tr -d ' '), agents: $(pgrep -x fridrive-agent | wc -l | tr -d ' '), fake CLIs: $(ps -Ao command | grep -c '[f]ake-proton-drive')"
  echo "test binaries (pid, elapsed, command):"
  ps -Ao pid,etime,command | grep -E '[t]arget/debug/(deps|build)/[^ ]*-[0-9a-f]{16}( |$)' |
    awk '{ n = split($3, p, "/"); $3 = p[n]; print }' | cut -c1-160
  echo "open fds: $(count lsof -nP), sockets: $(count netstat -an)"
  df -h . | tail -1
  echo "top cpu:"
  { ps -Ao pid,pcpu,rss,comm -r 2> /dev/null || ps -Ao pid,pcpu,rss,comm --sort=-pcpu; } | sed -n '2,11p'
  echo "top mem:"
  { ps -Ao pid,pcpu,rss,comm -m 2> /dev/null || ps -Ao pid,pcpu,rss,comm --sort=-rss; } | sed -n '2,6p'
}

post() {
  {
    echo "run $GITHUB_RUN_ID attempt $GITHUB_RUN_ATTEMPT, job $GITHUB_JOB ($RUNNER_OS), updated $(date -u +%H:%M:%S), $n readings"
    echo
    echo '```'
    for i in $(seq $((n > 20 ? n - 19 : 1)) $n); do cat "$dir/r.$i"; done | cut -c1-160
    echo '```'
  } | jq -Rs '{body: .}' > "$dir/body.json"
  if [ -z "$comment" ]; then
    comment=$(curl -s --max-time 15 -X POST -H "Authorization: Bearer $GH_TOKEN" \
      -H "Accept: application/vnd.github+json" \
      "$api/issues/$HEARTBEAT_ISSUE/comments" -d @"$dir/body.json" | jq -r '.id // empty')
  else
    curl -s -o /dev/null --max-time 15 -X PATCH -H "Authorization: Bearer $GH_TOKEN" \
      -H "Accept: application/vnd.github+json" \
      "$api/issues/comments/$comment" -d @"$dir/body.json"
  fi
}

while true; do
  n=$((n + 1))
  reading > "$dir/r.$n" 2>&1
  cat "$dir/r.$n"
  rm -f "$dir/r.$((n - 20))"
  if [ -n "$HEARTBEAT_ISSUE" ] && [ -n "$GH_TOKEN" ]; then post; fi
  sleep 30
done
