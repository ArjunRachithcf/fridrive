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
bin=$HOME/.local/bin
desktop=$HOME/.local/share/applications/org.fridrive.app.desktop
icon=$HOME/.local/share/icons/hicolor/256x256/apps/org.fridrive.app.png
case ${XDG_CONFIG_HOME:-} in
  /*) unit=$XDG_CONFIG_HOME/systemd/user/fridrive-agent.service ;;
  *) unit=$HOME/.config/systemd/user/fridrive-agent.service ;;
esac

if [ -L "$lib" ] || [ ! -f "$lib/uninstall.sh" ]; then
  die "FriDrive is not installed in $lib"
fi

if [ -e "$unit" ]; then
  agent=$(sed -n 's/^ExecStart="\(.*\)"$/\1/p' "$unit" |
    sed -e 's/%%/%/g' -e 's/\$\$/$/g' -e 's/\\\(.\)/\1/g')
  if [ "$agent" = "$(cd "$lib/bin" && pwd -P)/fridrive-agent" ]; then
    "$lib/bin/fri" service remove ||
      die "the service is not removed, so nothing else is; run this again once that works"
  else
    echo "Left the service as it is: it runs another Agent, $agent"
  fi
fi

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
echo "Your Library is untouched: it is in ~/.local/share/fridrive, unless you chose another folder."
