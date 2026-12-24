#!/bin/sh
# Installs FriDrive for this user, without root, or replaces an earlier
# install. It never touches the Library.
set -eu

die() {
  echo "install.sh: $*" >&2
  exit 1
}

case ${HOME:-} in
  /*) ;;
  *) die "HOME is not set to an absolute path" ;;
esac

src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd -P)
lib=$HOME/.local/lib/fridrive
new=$HOME/.local/lib/.fridrive.new
old=$HOME/.local/lib/.fridrive.old
bin=$HOME/.local/bin
desktop=$HOME/.local/share/applications/org.fridrive.app.desktop
hicolor=$HOME/.local/share/icons/hicolor
icon=$hicolor/256x256/apps/org.fridrive.app.png
case ${XDG_CONFIG_HOME:-} in
  /*) unit=$XDG_CONFIG_HOME/systemd/user/fridrive-agent.service ;;
  *) unit=$HOME/.config/systemd/user/fridrive-agent.service ;;
esac

# One run at a time. The lock goes with this process, however it ends; the
# empty file stays, as removing it would let two runs hold one each.
command -v flock >/dev/null || die "flock is missing; install util-linux"
mkdir -p "$HOME/.local/lib"
exec 9>>"$HOME/.local/lib/.fridrive.lock"
flock -n 9 || die "another install.sh or uninstall.sh is running; nothing was changed"

for part in bin/fri bin/fridrive-agent app/fridrive-app \
  share/org.fridrive.app.desktop share/org.fridrive.app.png \
  uninstall.sh README.txt LICENSE-MIT LICENSE-APACHE; do
  [ -f "$src/$part" ] || die "$src/$part is missing; unpack the package again"
done
"$src/bin/fri" --version >/dev/null ||
  die "fri does not run here; it needs a 64-bit PC (x86_64) with glibc 2.35 or newer"

# The service keeps the FriDrive folder it was installed with. One that is
# not written as `fri` writes it is not guessed: another folder is another
# Library.
library=
if [ -e "$unit" ]; then
  if [ "$(grep -cE 'FRIDRIVE_HOME|EnvironmentFile' "$unit")" = 1 ]; then
    library=$(LC_ALL=C sed -nE 's/^Environment="FRIDRIVE_HOME=(\/([^"\\%]|\\["\\]|%%)*)"$/\1/p' "$unit" |
      LC_ALL=C sed -e 's/%%/%/g' -e 's/\\\(.\)/\1/g')
  fi
  [ -n "$library" ] ||
    die "cannot tell which FriDrive folder the service in $unit uses; nothing was changed"
fi

mkdir -p "$bin" "${desktop%/*}" "${icon%/*}"

# What an install that was killed left: the new folder counts only once it
# is in its place, whole.
if [ -d "$old" ] && [ ! -e "$lib" ]; then
  mv "$old" "$lib"
fi
rm -rf "$new" "$old"
rm -f "$desktop.new" "$icon.new"

# Everything in the folder is replaced, so it must hold only FriDrive's.
if [ -L "$lib" ] || { [ -e "$lib" ] && [ ! -f "$lib/uninstall.sh" ]; }; then
  die "$lib is not from this installer; move it away first"
fi
for entry in "$lib"/* "$lib"/.[!.]* "$lib"/..?*; do
  [ -e "$entry" ] || [ -L "$entry" ] || continue
  case ${entry##*/} in
    bin | app | share | install.sh | uninstall.sh | README.txt | LICENSE-MIT | LICENSE-APACHE) ;;
    *) die "$entry is not from this installer; move it away first" ;;
  esac
done

# Until `undo` is empty, a step that fails brings the earlier install back.
undo=
finish() {
  status=$?
  trap - EXIT
  trap '' HUP INT TERM
  rm -rf "$new"
  if [ -n "$undo" ] && [ -d "$old" ]; then
    # By rename too: $lib is whole or not there, also when this is killed.
    if [ -e "$lib" ]; then
      mv "$lib" "$new"
    fi
    mv "$old" "$lib"
    echo "install.sh: failed; the earlier install is back" >&2
  fi
  rm -rf "$new" "$old"
  exit "$status"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM

# Copied whole, then swapped by rename, so what runs now keeps its files.
mkdir "$new"
for part in bin app share install.sh uninstall.sh README.txt LICENSE-MIT LICENSE-APACHE; do
  cp -R "$src/$part" "$new/"
done
undo=yes
if [ -d "$lib" ]; then
  mv "$lib" "$old"
fi
mv "$new" "$lib"

# Links $2 to $1, unless something else is there.
link() {
  if [ -L "$2" ] && [ "$(readlink "$2")" = "$1" ]; then
    return
  fi
  if [ -e "$2" ] || [ -L "$2" ]; then
    echo "Left $2 as it is: it is not from this installer. FriDrive's is $1"
  else
    ln -s "$1" "$2"
  fi
}
link "$lib/bin/fri" "$bin/fri"
link "$lib/app/fridrive-app" "$bin/fridrive-app"

# Quoted for Exec=, then escaped as every value in a .desktop file.
exec_path=$(printf '%s\n' "$lib/app/fridrive-app" |
  sed -e 's/[\\"`$]/\\&/g' -e 's/\\/\\\\/g' -e 's/%/%%/g')
if { [ -e "$desktop" ] || [ -L "$desktop" ]; } &&
  ! grep -qxF "Exec=\"$exec_path\"" "$desktop"; then
  echo "Left $desktop as it is: it is not from this installer."
else
  {
    grep -v '^Exec=' "$lib/share/org.fridrive.app.desktop"
    printf 'Exec="%s"\n' "$exec_path"
  } >"$desktop.new"
  mv "$desktop.new" "$desktop"
fi
png=share/org.fridrive.app.png
if { [ -e "$icon" ] || [ -L "$icon" ]; } &&
  ! cmp -s "$lib/$png" "$icon" && ! cmp -s "$old/$png" "$icon"; then
  echo "Left $icon as it is: it is not from this installer."
else
  cp "$lib/$png" "$icon.new"
  mv "$icon.new" "$icon"
  # A desktop trusts its icon cache until this folder is newer.
  touch "$hicolor"
fi
undo=

echo "Installed $("$lib/bin/fri" --version) in $lib."

if [ -n "$library" ]; then
  # Without the lock, which what it starts would keep.
  FRIDRIVE_HOME=$library "$lib/bin/fri" service install 9>&- ||
    die "the programs are installed, but the Agent that runs may still be the earlier one; run this again once \`systemctl --user\` works"
fi

echo
fri=fri
if [ "$(readlink "$bin/fri")" != "$lib/bin/fri" ]; then
  fri="$lib/bin/fri"
fi
case :${PATH:-}: in
  *:"$bin":*)
    found=$(command -v fri || :)
    if [ "$found" != "$bin/fri" ]; then
      echo "Your shell runs another fri first: $found"
      fri="$lib/bin/fri"
    fi
    ;;
  *)
    # shellcheck disable=SC2016 # the person's shell expands it
    printf '%s is not on your PATH. Add this line to ~/.profile, then log in again:\n  %s\n' \
      "$bin" 'export PATH="$HOME/.local/bin:$PATH"'
    ;;
esac
if [ -n "$library" ]; then
  echo "The new Agent runs. If the FriDrive app is open, close it and open it again."
else
  echo "Next, type: $fri service install"
  echo "Then: $fri init, or $fri join <ticket> if another Device has your Library"
fi
