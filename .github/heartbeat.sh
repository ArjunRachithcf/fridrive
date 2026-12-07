#!/usr/bin/env bash
# Prints how loaded the machine is every 30 s, so the last lines before a
# runner is lost show what it was doing (macOS diagnosis, #7).
while true; do
  echo "--- heartbeat $(date -u +%H:%M:%S)"
  uptime
  if command -v memory_pressure > /dev/null; then
    memory_pressure -Q 2> /dev/null | tail -1
    vm_stat | head -6
  else
    free -m
  fi
  echo "processes: $(ps -A | wc -l | tr -d ' '), agents: $(pgrep -x fridrive-agent | wc -l | tr -d ' '), fake CLIs: $(pgrep -f proton-drive | wc -l | tr -d ' ')"
  ps -Ao pid,ppid,pcpu,rss,comm -r 2> /dev/null | head -6 || ps -Ao pid,ppid,pcpu,rss,comm --sort=-pcpu | head -6
  sleep 30
done
