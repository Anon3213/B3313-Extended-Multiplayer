#!/bin/sh
# Adds B3313 Extended Multiplayer to this user's desktop: the control panel to the app menu,
# with its icon, and b3313-panel, b3313-bridge and b3313-server to ~/.local/bin. Nothing is
# copied there: they run from this folder, so keep it where it is, and run this again after
# moving it. No administrator is needed.
#
#   ./install.sh            add it, or bring it up to date with this folder
#   ./install.sh --remove   take it away again; this folder and the panel's own files stay
set -eu

here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin
apps=$data/applications
icons=$data/icons/hicolor/256x256/apps
programs="b3313-panel b3313-bridge b3313-server"

refresh() {
    # The menus and icon caches of desktops that keep them, where their tools are there.
    command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database -q "$apps" || true
    command -v gtk-update-icon-cache >/dev/null 2>&1 \
        && gtk-update-icon-cache -q -t "$data/icons/hicolor" 2>/dev/null || true
}

if [ "${1:-}" = "--remove" ]; then
    rm -f "$apps/b3313-panel.desktop" "$icons/b3313-panel.png"
    for program in $programs; do
        # Only a link this script made, never a program of that name put there otherwise.
        if [ -L "$bin/$program" ]; then rm -f "$bin/$program"; fi
    done
    refresh
    echo "Taken away from your desktop. This folder, and the panel's settings and games in"
    echo "$data/b3313-extended-multiplayer, are as they were."
    exit 0
fi

mkdir -p "$apps" "$icons" "$bin"
for program in $programs; do
    ln -sfn "$here/$program" "$bin/$program"
done
cp "$here/b3313-panel.png" "$icons/b3313-panel.png"
# The desktop entry, its Exec line naming this folder's panel. Inside the quotes a desktop
# entry's Exec takes, these four characters are written with a backslash.
program=$(printf '%s' "$here/b3313-panel" | sed 's/[\\"`$]/\\&/g')
{
    echo "[Desktop Entry]"
    printf 'Exec="%s" %%f\n' "$program"
    grep -v -e '^\[Desktop Entry\]' -e '^Exec=' "$here/b3313-panel.desktop"
} > "$apps/b3313-panel.desktop"
refresh

echo "B3313 Extended Multiplayer is in your app menu, and b3313-panel, b3313-bridge and"
echo "b3313-server are in $bin."
case ":$PATH:" in
    *":$bin:"*) ;;
    *) echo "To run them by name in a terminal, add $bin to your PATH." ;;
esac
