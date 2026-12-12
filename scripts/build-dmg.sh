#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TAURI_CONF="$ROOT_DIR/src-tauri/tauri.conf.json"
ENTITLEMENTS="$ROOT_DIR/src-tauri/Entitlements.plist"

TARGET="aarch64-apple-darwin"
OUTPUT_DIR="$ROOT_DIR/release"
SKIP_BUILD=false
SKIP_CLI=false
SIGN_IDENTITY="${APPLE_SIGNING_IDENTITY:-}"
NOTARIZE=false

usage() {
  cat <<EOF
Usage: $(basename "$0") [options]

Build and package Slipstream into a macOS .dmg installer.

Options:
  --target <triple>   Rust target triple: aarch64-apple-darwin (default),
                      x86_64-apple-darwin, universal-apple-darwin, or native
  --output <dir>      Output directory for .dmg and .sha256 (default: ./release)
  --skip-build        Skip frontend/Tauri/CLI build and package existing .app
  --skip-cli          Do not build or bundle slipstream-cli
  --sign <identity>   Code-signing identity (or set APPLE_SIGNING_IDENTITY)
  --notarize          Notarize and staple the .dmg (requires APPLE_API_KEY_P8_PATH,
                      APPLE_API_KEY_ID, APPLE_API_ISSUER)
  -h, --help          Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --target)
      TARGET="${2:-}"
      shift 2
      ;;
    --output)
      OUTPUT_DIR="${2:-}"
      shift 2
      ;;
    --skip-build)
      SKIP_BUILD=true
      shift
      ;;
    --skip-cli)
      SKIP_CLI=true
      shift
      ;;
    --sign)
      SIGN_IDENTITY="${2:-}"
      shift 2
      ;;
    --notarize)
      NOTARIZE=true
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "Error: macOS (Darwin) is required to build a .dmg." >&2
  exit 1
fi

for cmd in hdiutil ditto shasum; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    echo "Error: Required tool '$cmd' not found." >&2
    exit 1
  fi
done

if [[ ! -f "$TAURI_CONF" ]]; then
  echo "Error: Tauri config not found at $TAURI_CONF" >&2
  exit 1
fi

read_tauri_field() {
  local field="$1"
  if command -v node >/dev/null 2>&1; then
    node -e "const c = require('$TAURI_CONF'); process.stdout.write(String(c['$field'] ?? ''));"
  elif command -v python3 >/dev/null 2>&1; then
    python3 -c "import json; print(json.load(open('$TAURI_CONF')).get('$field', ''), end='')"
  else
    echo "Error: node or python3 is required to parse $TAURI_CONF" >&2
    exit 1
  fi
}

PRODUCT_NAME="$(read_tauri_field productName)"
VERSION="$(read_tauri_field version)"

if [[ -z "$PRODUCT_NAME" || -z "$VERSION" ]]; then
  echo "Error: Failed to read productName/version from $TAURI_CONF" >&2
  exit 1
fi

case "$TARGET" in
  aarch64-apple-darwin)
    DMG_ARCH="aarch64"
    BUNDLE_BASE="$ROOT_DIR/target/$TARGET/release/bundle/macos"
    CLI_BIN_SRC="$ROOT_DIR/target/$TARGET/release/slipstream-cli"
    ;;
  x86_64-apple-darwin)
    DMG_ARCH="x86_64"
    BUNDLE_BASE="$ROOT_DIR/target/$TARGET/release/bundle/macos"
    CLI_BIN_SRC="$ROOT_DIR/target/$TARGET/release/slipstream-cli"
    ;;
  universal-apple-darwin)
    DMG_ARCH="universal"
    BUNDLE_BASE="$ROOT_DIR/target/$TARGET/release/bundle/macos"
    CLI_BIN_SRC="$ROOT_DIR/target/$TARGET/release/slipstream-cli"
    ;;
  native)
    DMG_ARCH="$(uname -m)"
    [[ "$DMG_ARCH" == "arm64" ]] && DMG_ARCH="aarch64"
    BUNDLE_BASE="$ROOT_DIR/target/release/bundle/macos"
    CLI_BIN_SRC="$ROOT_DIR/target/release/slipstream-cli"
    ;;
  *)
    echo "Error: Unsupported target '$TARGET'" >&2
    exit 1
    ;;
esac

APP_PATH="$BUNDLE_BASE/$PRODUCT_NAME.app"
DMG_NAME="${PRODUCT_NAME}_${VERSION}_${DMG_ARCH}.dmg"
DMG_PATH="$OUTPUT_DIR/$DMG_NAME"

if [[ "$SKIP_BUILD" == false ]]; then
  echo "==> Building $PRODUCT_NAME v$VERSION ($TARGET)..."
  cd "$ROOT_DIR"

  if [[ ! -d "$ROOT_DIR/node_modules" ]]; then
    echo "==> Installing frontend dependencies..."
    npm ci
  fi

  TAURI_ARGS=(build --bundles app --no-sign)
  if [[ "$TARGET" != "native" ]]; then
    TAURI_ARGS+=(--target "$TARGET")
  fi
  # build-dmg.sh handles inside-out codesigning and notarization after bundling slipstream-cli;
  # pass --no-sign and strip Apple signing env vars so tauri-bundler never attempts to sign
  # prematurely (or with an empty APPLE_SIGNING_IDENTITY="") before slipstream-cli is added.
  env \
    -u APPLE_SIGNING_IDENTITY \
    -u APPLE_CERTIFICATE \
    -u APPLE_CERTIFICATE_PASSWORD \
    -u APPLE_API_KEY \
    -u APPLE_API_KEY_PATH \
    -u APPLE_API_ISSUER \
    -u APPLE_API_KEY_ID \
    -u APPLE_ID \
    -u APPLE_PASSWORD \
    -u APPLE_TEAM_ID \
    -u APPLE_DEVELOPMENT_TEAM \
    npx tauri "${TAURI_ARGS[@]}"

  if [[ "$SKIP_CLI" == false && "$TARGET" != "universal-apple-darwin" ]]; then
    echo "==> Building slipstream-cli..."
    CARGO_ARGS=(build --release --bin slipstream-cli)
    if [[ "$TARGET" != "native" ]]; then
      CARGO_ARGS+=(--target "$TARGET")
    fi
    cargo "${CARGO_ARGS[@]}"

    if [[ -f "$CLI_BIN_SRC" && -d "$APP_PATH/Contents/MacOS" ]]; then
      cp "$CLI_BIN_SRC" "$APP_PATH/Contents/MacOS/slipstream-cli"
      chmod +x "$APP_PATH/Contents/MacOS/slipstream-cli"
    fi
  fi
fi

if [[ ! -d "$APP_PATH" ]]; then
  echo "Error: App bundle not found at $APP_PATH" >&2
  echo "Run without --skip-build or verify --target matches your build." >&2
  exit 1
fi

if [[ -z "${SIGN_IDENTITY//[[:space:]]/}" ]]; then
  SIGN_IDENTITY=""
fi

if [[ -n "$SIGN_IDENTITY" ]]; then
  echo "==> Signing $PRODUCT_NAME.app inside-out (Hardened Runtime)..."
  for bin in "$APP_PATH/Contents/MacOS/"*; do
    codesign --force --options runtime --timestamp \
      --entitlements "$ENTITLEMENTS" \
      --sign "$SIGN_IDENTITY" "$bin"
  done
  codesign --force --options runtime --timestamp \
    --entitlements "$ENTITLEMENTS" \
    --sign "$SIGN_IDENTITY" "$APP_PATH"
  codesign --verify --strict --verbose=2 "$APP_PATH"
else
  echo "==> Ad-hoc signing $PRODUCT_NAME.app inside-out (no Apple Developer ID)..."
  for bin in "$APP_PATH/Contents/MacOS/"*; do
    codesign --force --sign - "$bin"
  done
  codesign --force --sign - --entitlements "$ENTITLEMENTS" "$APP_PATH"
  codesign --verify --strict --verbose=2 "$APP_PATH"
fi

STAGING_DIR="$(mktemp -d "${TMPDIR:-/tmp}/slipstream-dmg.XXXXXX")"
cleanup() {
  rm -rf "$STAGING_DIR"
}
trap cleanup EXIT

echo "==> Staging DMG contents..."
mkdir -p "$OUTPUT_DIR"
ditto "$APP_PATH" "$STAGING_DIR/$PRODUCT_NAME.app"
ln -s /Applications "$STAGING_DIR/Applications"

rm -f "$DMG_PATH"
echo "==> Creating $DMG_NAME..."
hdiutil create \
  -volname "$PRODUCT_NAME" \
  -srcfolder "$STAGING_DIR" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "$DMG_PATH"

if [[ -z "${SIGN_IDENTITY//[[:space:]]/}" ]]; then
  SIGN_IDENTITY=""
fi

if [[ -n "$SIGN_IDENTITY" ]]; then
  echo "==> Signing $DMG_NAME..."
  codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG_PATH"
fi

if [[ "$NOTARIZE" == true ]]; then
  if [[ -z "$SIGN_IDENTITY" ]]; then
    echo "Error: --notarize requires code signing (--sign or APPLE_SIGNING_IDENTITY)." >&2
    exit 1
  fi
  for var in APPLE_API_KEY_P8_PATH APPLE_API_KEY_ID APPLE_API_ISSUER; do
    if [[ -z "${!var:-}" ]]; then
      echo "Error: --notarize requires $var to be set." >&2
      exit 1
    fi
  done
  echo "==> Submitting $DMG_NAME to Apple Notary Service..."
  xcrun notarytool submit "$DMG_PATH" \
    --key "$APPLE_API_KEY_P8_PATH" \
    --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER" \
    --wait
  xcrun stapler staple "$DMG_PATH"
fi

(
  cd "$OUTPUT_DIR"
  shasum -a 256 "$DMG_NAME" > "$DMG_NAME.sha256"
)

DMG_SIZE="$(du -sh "$DMG_PATH" | awk '{print $1}')"
echo "==> Done!"
echo "    DMG:    $DMG_PATH ($DMG_SIZE)"
echo "    SHA256: $(cat "$DMG_PATH.sha256")"
