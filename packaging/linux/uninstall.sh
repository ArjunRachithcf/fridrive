#!/bin/sh
# Removes what install.sh put in this user's home. It never touches the
# Library.
set -eu

die() {
  echo "uninstall.sh: $*" >&2
  exit 1
}

case ${HOME:-} in
  /*) ;;
  *) die "HOME is not set to an absolute path" ;;
esac

lib=$HOME/.local/lib/fridrive
new=$HOME/.local/lib/.fridrive.new
old=$HOME/.local/lib/.fridrive.old
bin=$HOME/.local/bin
desktop=$HOME/.local/share/applications/org.fridrive.app.desktop
icon=$HOME/.local/share/icons/hicolor/256x256/apps/org.fridrive.app.png
case ${XDG_CONFIG_HOME:-} in
  /*) unit=$XDG_CONFIG_HOME/systemd/user/fridrive-agent.service ;;
  *) unit=$HOME/.config/systemd/user/fridrive-agent.service ;;
esac

[ -d "$HOME/.local/lib" ] || die "FriDrive is not installed in $lib"
# One run at a time. The lock goes with this process, however it ends; the
# empty file stays, as removing it would let two runs hold one each.
command -v flock >/dev/null || die "flock is missing; install util-linux"
exec 9>>"$HOME/.local/lib/.fridrive.lock"
flock -n 9 || die "another install.sh or uninstall.sh is running; nothing was changed"

# What an install that was killed left: the earlier folder, if it is
# the only one, else pieces.
if [ -d "$old" ] && [ ! -e "$lib" ]; then
  mv "$old" "$lib"
fi
rm -rf "$new" "$old"
rm -f "$desktop.new" "$icon.new"

if [ -L "$lib" ] || [ ! -f "$lib/uninstall.sh" ]; then
  die "FriDrive is not installed in $lib"
fi

real=$(cd "$lib/.." && pwd -P)
if [ -e "$unit" ]; then
  agent=$(sed -n 's/^ExecStart="\(.*\)"$/\1/p' "$unit" |
    sed -e 's/%%/%/g' -e 's/\$\$/$/g' -e 's/\\\(.\)/\1/g')
  [ -n "$agent" ] ||
    die "cannot tell which Agent the service in $unit runs; nothing was removed"
  if [ "$agent" = "$real/fridrive/bin/fridrive-agent" ]; then
    "$lib/bin/fri" service remove 9>&- ||
      die "the service is not removed, so nothing else is; run this again once that works"
  else
    echo "Left the service as it is: it runs another Agent, $agent"
  fi
fi

# An Agent of these programs, or of ones they replaced, that no service
# stopped.
running=
for exe in /proc/[0-9]*/exe; do
  case $(readlink "$exe" || :) in
    "$real/fridrive/bin/fridrive-agent" | "$real/.fridrive.old/bin/fridrive-agent (deleted)")
      pid=${exe#/proc/}
      running="$running ${pid%/exe}"
      ;;
  esac
done

for link in "$bin/fri" "$bin/fridrive-app"; do
  case $(readlink "$link" || :) in
    "$lib/bin/fri" | "$lib/app/fridrive-app") rm "$link" ;;
  esac
done
exec_path=$(printf '%s\n' "$lib/app/fridrive-app" |
  sed -e 's/[\\"`$]/\\&/g' -e 's/\\/\\\\/g' -e 's/%/%%/g')
if [ -f "$desktop" ] && grep -qxF "Exec=\"$exec_path\"" "$desktop"; then
  rm "$desktop"
fi
if cmp -s "$lib/share/org.fridrive.app.png" "$icon"; then
  rm "$icon"
fi

# By name, so anything else in the folder stays; uninstall.sh last, so one
# that was stopped can run again.
for part in bin app share install.sh README.txt LICENSE-MIT LICENSE-APACHE uninstall.sh; do
  rm -rf "${lib:?}/$part"
done
rmdir "$lib" 2>/dev/null || echo "Left $lib: it holds files that are not from the installer."

echo "Removed FriDrive's programs."
if [ -n "$running" ]; then
  echo "An Agent started without the service still runs. To stop it, type: kill$running"
fi
echo "Your Library is untouched: it is in ~/.local/share/fridrive, unless you chose another folder."
