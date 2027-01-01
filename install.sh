#!/bin/sh
set -eu

fail() {
    printf '%s\n' "$1" >&2
    exit 1
}

development_identity() {
    identities=$(security find-identity "$@" -p codesigning) ||
        fail 'Cannot read signing identities from the keychain.'
    matches=$(printf '%s\n' "$identities" | awk '
        length($2) == 40 && $2 ~ /^[[:xdigit:]]+$/ &&
        $3 == "\"Apple" && $4 == "Development:" { print $2 }
    ')
    [ "${#matches}" -le 40 ] || fail 'Found multiple Apple Development identities. Composer needs exactly one.'
    printf '%s\n' "$matches"
}

[ "$(uname -s)" = Darwin ] || fail 'Run this installer on macOS.'
app=/Applications/Composer.app
binary=$app/Contents/MacOS/composer
link=$HOME/.local/bin/composer
if [ -e "$link" ] || [ -L "$link" ]; then
    [ "$(readlink "$link")" = "$binary" ] || fail "Refusing to replace $link."
fi
/usr/bin/which -a composer | while IFS= read -r executable; do
    [ "$executable" -ef "$binary" ] || fail "Refusing to shadow $executable."
done

cd "$(dirname "$0")"
command -v cargo >/dev/null || fail 'Install Rust with Cargo from https://rustup.rs/'
command -v nvim >/dev/null || fail 'Install Neovim and put nvim on your PATH.'
xcode_help='Install Xcode and select it in Xcode > Settings > Locations > Command Line Tools.'
developer=$(xcode-select -p) || fail "$xcode_help"
[ -x "$developer/usr/bin/xcodebuild" ] || fail "$xcode_help"

identity=$(development_identity -v)
if [ -z "$identity" ]; then
    identity=$(development_identity)
    [ -n "$identity" ] ||
        fail 'Create a certificate in Xcode > Settings > Apple Accounts > Manage Certificates > + > Apple Development.'

    invalid='Your Apple Development identity is invalid. Check its expiration and trust chain in Keychain Access.'
    pin=dcf21878c77f4198e4b4614f03d696d89c66c66008d4244e1b99161aac91601f
    certificates=$(security find-certificate -a -Z -c 'Apple Worldwide Developer Relations') ||
        fail 'Cannot check the keychain for Apple WWDR G3.'
    if printf '%s\n' "$certificates" | grep -Fxiq "SHA-256 hash: $pin"; then
        fail "$invalid"
    fi

    ca="$developer/../SharedFrameworks/DVTFoundation.framework/Versions/A/Resources/AppleWWDRCA-2030.cer"
    hash=$(shasum -a 256 "$ca" | awk '{print tolower($1)}')
    [ "$hash" = "$pin" ] ||
        fail 'Cannot verify the Apple WWDR G3 certificate in Xcode. Check your Xcode installation.'
    [ -t 0 ] && [ -t 2 ] || fail 'Apple WWDR G3 is missing. Run ./install.sh in a terminal to add it.'
    printf '%s' 'Add the missing Apple WWDR G3 intermediate certificate from Xcode to your login keychain? [y/N] ' >&2
    read -r answer || answer=
    case "$answer" in
        y|Y|[Yy][Ee][Ss]) security add-certificates -k "$HOME/Library/Keychains/login.keychain-db" "$ca" ;;
        *) fail 'Installation cancelled.' ;;
    esac

    identity=$(development_identity -v)
    [ -n "$identity" ] || fail "$invalid"
fi

stage=$(mktemp -d /Applications/.Composer.XXXXXXXX)
trap 'rm -rf "$stage"' EXIT
trap 'exit 1' HUP INT TERM
sh package.sh "$identity" "$stage/Composer.app" >/dev/null

mode=install
[ ! -L "$app" ] || fail "Refusing to replace the symlink at $app."
if [ -e "$app" ]; then
    [ -f "$binary" ] || fail "Expected a Composer app at $app."
    codesign --verify --strict -R='identifier "com.nikbrunner.Draft"' "$app" || fail "Cannot verify the existing app at $app."
    mode=swap
fi

swift -e '
import Darwin
let args = CommandLine.arguments
let flags = args[3] == "swap" ? RENAME_SWAP : RENAME_EXCL
if renamex_np(args[1], args[2], UInt32(flags)) != 0 {
    perror("renamex_np")
    exit(1)
}
' "$stage/Composer.app" "$app" "$mode"

if [ ! -L "$link" ]; then
    mkdir -p "$HOME/.local/bin"
    ln -s "$binary" "$link"
fi
printf 'Installed %s\n' "$app"
