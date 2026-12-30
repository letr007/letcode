#!/bin/sh
set -eu
export LC_ALL=C

progress=--silent
if [ -t 2 ] && [ "${TERM:-}" != dumb ]; then
    progress=--progress-bar
fi

step() { printf '==> %s\n' "$*" >&2; }
log() { printf '    %s\n' "$*" >&2; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

fetch() {
    curl -qfSL --proto '=https' --connect-timeout 4 --max-redirs 8 "$@"
}

resolve_release() {
    if fetch -s --max-time 8 --max-filesize 65536 -o "$tmp/sums" "$releases/$release/SHA256SUMS"; then
        return
    fi

    log 'Trying release digests from api.github.com...'
    fetch -s --max-time 8 --max-filesize 1048576 -o "$tmp/release" \
        "https://api.github.com/repos/letr007/letcode/releases/$api_release" || die 'Cannot get a trusted checksum from GitHub.'
    awk -F '"' '
        /^[[:space:]]*"name":/ { name = $4 }
        /^[[:space:]]*"digest":/ && $4 ~ /^sha256:/ { print substr($4, 8), name }
    ' "$tmp/release" > "$tmp/sums"
}

probe() {
    stats=$(fetch --range 0-524287 --max-filesize 524288 --max-time 5 \
        -o /dev/null -w '%{http_code} %{size_download} %{speed_download}' "$2" 2>/dev/null) || {
        [ "$?" -eq 28 ] || stats=''
    }
    speed=$(printf '%s\n' "$stats" | awk '{print (($1 == 206 && $2 > 0) ? int($3 / 1024) : 0)}')
    log "$1: $speed KiB/s"
    printf '%s %s %s\n' "$speed" "$1" "$2"
}

download() {
    step "Downloading letcode v$version from $1"
    fetch "$progress" --max-time 300 --speed-limit 16384 --speed-time 15 --max-filesize 134217728 \
        -o "$tmp/archive" "$2" || return 1
    actual=$($hash < "$tmp/archive") || die 'Cannot compute SHA-256.'
    if [ "${actual%% *}" != "$expected" ]; then
        log "SHA-256 mismatch via $1."
        return 1
    fi
}

get_archive() {
    direct="$releases/download/v$version/$asset"
    case ${LETCODE_GH_PROXY:-auto} in
        off) download GitHub "$direct" || die 'Download failed.'; return ;;
        auto) set -- gh-proxy.org ghproxy.net ;;
        *) die 'Expected LETCODE_GH_PROXY=auto or off.' ;;
    esac
    step 'Checking download speed'
    probe GitHub "$direct" > "$tmp/speed.GitHub"
    if [ "$speed" -ge 256 ]; then
        download GitHub "$direct" && return
        : > "$tmp/speed.GitHub"
    fi

    for proxy do
        probe "$proxy" "https://$proxy/$direct" > "$tmp/speed.$proxy" &
    done
    wait
    sort -k1,1nr -k2,2 "$tmp"/speed.* > "$tmp/routes"
    while read -r _ name url; do
        download "$name" "$url" && return
    done < "$tmp/routes"
    die 'Download failed on all routes.'
}

configure_path() {
    case ":$PATH:" in
        *:"$bin":*)
            if [ "$(command -v letcode || :)" = "$bin/letcode" ]; then
                log 'Run letcode to get started.'
            else
                log "Another letcode takes precedence. Run $bin/letcode instead."
            fi
            return ;;
    esac

    shell=${SHELL:-sh}
    case ${shell##*/} in
        zsh) rc=${ZDOTDIR:-$HOME}/.zshrc ;;
        bash) rc=$HOME/.bashrc ;;
        fish) rc=${XDG_CONFIG_HOME:-$HOME/.config}/fish/config.fish ;;
        sh|dash|ksh) rc=$HOME/.profile ;;
        *) log "Add $bin to your PATH to run letcode."; return ;;
    esac

    case "$bin" in
        *:*|*[[:cntrl:]]*) log 'Cannot add this directory to PATH automatically.'; return ;;
    esac
    if [ "$bin" = "$HOME/.local/bin" ]; then
        dir="\"\$HOME/.local/bin\""
    else
        if [ "${shell##*/}" = fish ]; then
            dir=$(printf '%s\n' "$bin" | sed "s/\\\\/\\\\\\\\/g; s/'/\\\\'/g")
        else
            dir=$(printf '%s\n' "$bin" | sed "s/'/'\\\\''/g")
        fi
        dir="'$dir'"
    fi
    if [ "${shell##*/}" = fish ]; then
        activate="fish_add_path --path $dir"
        line=$activate
    else
        activate="export PATH=$dir:\"\$PATH\""
        line="case \":\$PATH:\" in *:$dir:*) ;; *) $activate ;; esac"
    fi

    if [ -f "$rc" ] && grep -Fxq "$line" "$rc"; then
        log "PATH already configured in $rc."
    elif mkdir -p "${rc%/*}" && printf '\n%s\n' "$line" >> "$rc"; then
        step "Added $bin to PATH in $rc"
    else
        log "Could not update $rc. Add this line manually:"
        log "$line"
        return
    fi
    log 'Restart your terminal or run:'
    log "$activate"
    log 'Then run letcode to get started. Enjoy :)'
}

main() {
    for tool in curl awk tar mktemp; do
        command -v "$tool" >/dev/null || die "Missing command: $tool"
    done
    if command -v sha256sum >/dev/null; then
        hash=sha256sum
    elif command -v shasum >/dev/null; then
        hash='shasum -a 256'
    else
        die 'Install sha256sum or shasum first.'
    fi
    case $(uname -s) in
        Darwin) os=apple-darwin ;;
        Linux) os=unknown-linux-gnu ;;
        *) die 'Supported systems: macOS and Linux (glibc).' ;;
    esac
    case $(uname -m) in
        arm64|aarch64) arch=aarch64 ;;
        x86_64|amd64) arch=x86_64 ;;
        *) die 'Supported architectures: x86_64 and ARM64.' ;;
    esac

    releases=https://github.com/letr007/letcode/releases
    requested=${LETCODE_VERSION:-latest}
    if [ "$requested" = latest ]; then
        release=latest/download
        api_release=latest
    else
        requested=${requested#v}
        printf '%s\n' "$requested" | awk 'NR != 1 || !/^[0-9]+\.[0-9]+\.[0-9]+$/ {exit 1}' || die 'Expected LETCODE_VERSION=x.y.z.'
        release=download/v$requested
        api_release=tags/v$requested
    fi

    bin=${LETCODE_INSTALL_DIR:-"$HOME/.local/bin"}
    case "$bin" in /*) ;; *) die 'LETCODE_INSTALL_DIR must be an absolute path.' ;; esac
    mkdir -p "$bin"
    [ ! -d "$bin/letcode" ] || die "$bin/letcode is a directory."
    tmp=$(mktemp -d "$bin/.letcode.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    step "Checking release for $(uname -s) $arch"
    resolve_release
    entry=$(awk -v target="$arch-$os" -v ver="$requested" '
        length($1) == 64 && $1 ~ /^[0-9a-f]+$/ && $2 ~ /^letcode-[0-9]+\.[0-9]+\.[0-9]+-/ {
            split($2, parts, "-")
            if ((ver == "latest" || parts[2] == ver) && $2 == "letcode-" parts[2] "-" target ".tar.gz") {
                print $1, parts[2]
                matches++
            }
        }
        END { exit (matches != 1) }
    ' "$tmp/sums") || die "No unique checksum for $requested on $arch-$os."
    expected=${entry% *}
    version=${entry#* }
    folder=letcode-$version-$arch-$os
    asset=$folder.tar.gz
    get_archive
    log 'SHA-256 verified'

    tar -xOzf "$tmp/archive" "$folder/letcode" > "$tmp/letcode"
    [ -s "$tmp/letcode" ] || die 'Empty executable.'
    chmod 755 "$tmp/letcode"
    mv -f "$tmp/letcode" "$bin/letcode"
    step "Installed letcode v$version to $bin/letcode"
    configure_path
}

main
