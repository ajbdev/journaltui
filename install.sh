#!/bin/sh
set -e

REPO="ajbdev/journaltui"
INSTALL_DIR="${JOURNALTUI_INSTALL_DIR:-$HOME/.local/bin}"

main() {
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux)
            case "$arch" in
                x86_64)  target="x86_64-unknown-linux-gnu" ;;
                aarch64) target="aarch64-unknown-linux-gnu" ;;
                *)       die "unsupported architecture: $arch" ;;
            esac
            ;;
        Darwin)
            case "$arch" in
                x86_64)  target="x86_64-apple-darwin" ;;
                arm64)   target="aarch64-apple-darwin" ;;
                *)       die "unsupported architecture: $arch" ;;
            esac
            ;;
        *)
            die "unsupported OS: $os (use the Windows zip from GitHub releases)"
            ;;
    esac

    if [ -n "$1" ]; then
        tag="$1"
    else
        tag="$(latest_tag)"
    fi

    url="https://github.com/${REPO}/releases/download/${tag}/journaltui-${tag}-${target}.tar.gz"

    echo "installing journaltui ${tag} (${target})"
    echo "  from: ${url}"
    echo "  to:   ${INSTALL_DIR}/journaltui"

    tmpdir="$(mktemp -d)"
    trap 'rm -rf "$tmpdir"' EXIT

    download "$url" "$tmpdir/journaltui.tar.gz"
    tar xzf "$tmpdir/journaltui.tar.gz" -C "$tmpdir"

    mkdir -p "$INSTALL_DIR"
    mv "$tmpdir/journaltui" "$INSTALL_DIR/journaltui"
    chmod +x "$INSTALL_DIR/journaltui"

    echo "done"

    if ! echo "$PATH" | tr ':' '\n' | grep -qx "$INSTALL_DIR"; then
        echo ""
        echo "note: ${INSTALL_DIR} is not in your PATH"
        echo "  add this to your shell profile:"
        echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    fi
}

latest_tag() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
            | grep '"tag_name"' | head -1 | cut -d'"' -f4
    elif command -v wget >/dev/null 2>&1; then
        wget -qO- "https://api.github.com/repos/${REPO}/releases/latest" \
            | grep '"tag_name"' | head -1 | cut -d'"' -f4
    else
        die "curl or wget required"
    fi
}

download() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$2" "$1"
    else
        die "curl or wget required"
    fi
}

die() {
    echo "error: $1" >&2
    exit 1
}

main "$@"
