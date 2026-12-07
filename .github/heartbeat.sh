#!/usr/bin/env bash
# Prints a reading of how loaded the machine is every 30 s. Local only: it
# sends nothing anywhere. On macOS CI the runner is lost during cargo test
# unless these readings run beside it (#80).
dir=$(mktemp -d)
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

while true; do
  n=$((n + 1))
  reading 2>&1
  sleep 30
done
