#!/bin/bash
set -euo pipefail
unset CDPATH

plain=false
case ${1:-} in
    --plain) plain=true ;;
    '') ;;
    *) echo 'Usage: reinstall-composer.sh [--plain]' >&2; exit 1 ;;
esac

# Only fixed messages go to the agents, never installer output or hook input.
finish() {
    if $plain; then
        if [[ -n ${1:-} ]]; then printf '%s\n' "$1"; fi
    elif [[ -n ${1:-} ]]; then
        printf '{"systemMessage":"%s"}\n' "$1"
    else
        echo '{}'
    fi
    exit 0
}

fail() {
    if $plain; then
        printf '%s\n' "$1" >&2
        exit 1
    fi
    if [[ $active == false ]]; then
        printf '{"decision":"block","reason":"%s"}\n' "$1"
        exit 0
    fi
    finish "$1"
}

[[ $(uname -s) == Darwin ]] || finish
active=true
if ! $plain; then
    input=$(cat)
    active=$(plutil -extract stop_hook_active raw -expect bool - <<<"$input" 2>/dev/null) ||
        fail 'Cannot read the Stop hook state. Skipped Composer installation.'
    cwd=$(plutil -extract cwd raw -expect string - <<<"$input" 2>/dev/null) || cwd=$PWD
fi
cd -P "$(dirname "$0")/../.." || fail 'Cannot find the Composer checkout.'
if ! $plain && [[ $(git -C "$cwd" rev-parse --show-toplevel 2>/dev/null) != "$PWD" ]]; then
    finish
fi

input_stamp() {
    local path paths=()
    for path in src assets/Composer.icon Cargo.toml Cargo.lock build.rs package.sh install.sh; do
        if [[ -e $path ]]; then paths+=("$path"); fi
    done
    # shasum includes each filename, so renames count even when the bytes match.
    LC_ALL=C find -s "${paths[@]}" \( -type f -o -type l \) -exec shasum -a 256 {} + |
        shasum -a 256
}

# install.sh swaps the app atomically, including installs from other checkouts.
binary=/Applications/Composer.app/Contents/MacOS/composer
app_identity() {
    [[ -f $binary && -x $binary ]] && stat -f '%d:%i:%m' "$binary"
}

stamp=target/reinstall-composer.stamp
mkdir -p target || fail 'Cannot create the Composer target directory.'
# Every checkout installs to the same app. Closing fd 9 releases the lock.
mkdir -p "$HOME/Library/Caches" || fail 'Cannot create the cache directory.'
exec 9>>"$HOME/Library/Caches/com.nikbrunner.composer-install.lock" || fail 'Cannot open the Composer install lock.'
lockf -t 600 9 || fail 'Cannot acquire the Composer install lock.'
inputs=$(input_stamp) || fail 'Cannot read the Composer build inputs.'
if [[ -f $stamp ]] && installed=$(app_identity) && [[ $(<"$stamp") == "$inputs $installed" ]]; then
    finish
fi

./install.sh </dev/null >/dev/null 2>&1 ||
    fail 'Composer installation failed. Run ./install.sh in a terminal to see the error.'
installed=$(app_identity) || fail 'Cannot verify the installed Composer binary.'
current=$(input_stamp) || fail 'Cannot read the Composer build inputs.'
[[ $current == "$inputs" ]] || fail 'Composer changed during installation. Run the install hook again.'
printf '%s\n' "$inputs $installed" >"$stamp" || fail 'Cannot save the Composer install stamp.'

message='Installed Composer.'
link=$HOME/.local/bin/composer
if [[ -L $link && $(readlink -n "$link" 2>/dev/null && printf .) == "$binary." ]]; then
    message+=' Warning: Could not remove the old symlink at ~/.local/bin/composer.'
fi
if pgrep -x composer >/dev/null; then
    message+=' Finish or copy your draft before you quit and reopen Composer to use the new build.'
fi
finish "$message"
