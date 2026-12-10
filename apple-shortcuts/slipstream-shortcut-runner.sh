#!/bin/zsh
# Apple Shortcuts "Run Shell Script" actions for Slipstream (zero WebView wakeup over 0600 ipc.sock)
# Install CLI symlink: ln -sf /Applications/Slipstream.app/Contents/MacOS/slipstream-cli /usr/local/bin/slipstream

SLIPSTREAM_BIN="${SLIPSTREAM_BIN:-/Applications/Slipstream.app/Contents/MacOS/slipstream-cli}"
exec "$SLIPSTREAM_BIN" "$@"
