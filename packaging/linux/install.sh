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

for part in bin/fri bin/fridrive-agent app/fridrive-app \
  share/org.fridrive.app.desktop share/org.fridrive.app.png \
  uninstall.sh README.txt LICENSE-MIT LICENSE-APACHE; do
  [ -f "$src/$part" ] || die "$src/$part is missing; unpack the package again"
done
"$src/bin/fri" --version >/dev/null ||
  die "fri does not run here; it needs a 64-bit PC (x86_64) with glibc 2.35 or newer"

mkdir -p "$HOME/.local/lib" "$bin" "${desktop%/*}" "${icon%/*}"

# What an install that was killed left: the new folder counts only once it
# is in its place, whole.
if [ -d "$old" ] && [ ! -e "$lib" ]; then
  mv "$old" "$lib"
fi
rm -rf "$new" "$old"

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
  if [ -n "$undo" ] && [ -d "$old" ]; then
    rm -rf "$lib"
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
cp "$lib/share/org.fridrive.app.png" "$icon.new"
mv "$icon.new" "$icon"
# A desktop trusts its icon cache until this folder is newer.
touch "$hicolor"
undo=

echo "Installed $("$lib/bin/fri" --version) in $lib."

if [ -e "$unit" ]; then
  # The service keeps the FriDrive folder it was installed with.
  home=$(sed -n 's/^Environment="FRIDRIVE_HOME=\(.*\)"$/\1/p' "$unit" |
    sed -e 's/%%/%/g' -e 's/\\\(.\)/\1/g')
  if [ -n "$home" ]; then
    export FRIDRIVE_HOME="$home"
  fi
  "$lib/bin/fri" service install ||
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
if [ -e "$unit" ]; then
  echo "The new Agent runs. If the FriDrive app is open, close it and open it again."
else
  echo "Next, type: $fri service install"
  echo "Then: $fri init, or $fri join <ticket> if another Device has your Library"
fi
