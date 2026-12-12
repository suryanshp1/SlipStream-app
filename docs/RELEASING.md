# Releasing Slipstream (macOS Apple Silicon)

**App Repository:** `https://github.com/suryanshp1/SlipStream-app`  
**Web & Docs Repository:** `https://github.com/suryanshp1/SlipStream-web`  
**Target Platform:** macOS 13.0+ (Ventura) on Apple Silicon (`aarch64-apple-darwin`)

---

## 1. Pre-Release Verification (Local)

Run the full test and build suite on macOS Apple Silicon before tagging:

```bash
git checkout main && git pull origin main

# Run all Rust workspace tests (core, MSE/PE, VPN net, guards, librqbit)
cargo test --workspace
cargo test -p librqbit piece_tracker

# Verify frontend TypeScript/Vite bundle
npm ci
npm run build

# Optional: dry-run local DMG packaging without signing
./scripts/build-dmg.sh --target aarch64-apple-darwin
```

---

## 2. Bump Version Consistently

Update the version string (`X.Y.Z`, e.g., `1.0.1`) in **all three** versioned manifests so the app, DMG filename, and CLI report the exact same version:

1. `src-tauri/tauri.conf.json` -> `"version": "X.Y.Z"`
2. `package.json` -> `"version": "X.Y.Z"`
3. `src-tauri/Cargo.toml` -> `version = "X.Y.Z"` (then run `cargo check` to update `Cargo.lock`)
4. Update `packaging/homebrew/slipstream.rb` if bumping locally, or let CI update the tap automatically.

Commit and push:

```bash
git add src-tauri/tauri.conf.json package.json src-tauri/Cargo.toml Cargo.lock
git commit -m "chore(release): bump version to vX.Y.Z"
git push origin main
```

---

## 3. Tag & Trigger GitHub Actions Release

```bash
git tag -a "vX.Y.Z" -m "Release vX.Y.Z"
git push origin "vX.Y.Z"
```

This triggers `.github/workflows/release-macos.yml` on `macos-15` (Apple Silicon), which:
1. Verifies the `v*` tag matches `src-tauri/tauri.conf.json`, `package.json`, and `src-tauri/Cargo.toml`.
2. Runs `cargo test --workspace`.
3. Imports the Developer ID `.p12` certificate into a temporary keychain (when configured).
4. Builds `Slipstream.app` + `slipstream-cli` via `./scripts/build-dmg.sh`.
5. Ad-hoc signs inside-out (`codesign --force --sign -`) by default, or signs with Hardened Runtime, notarizes via `xcrun notarytool`, and staples the Gatekeeper ticket when `APPLE_*` secrets are configured.
6. Generates `release/Slipstream_X.Y.Z_aarch64.dmg.sha256`.
7. Creates GitHub Release `vX.Y.Z` and uploads `.dmg` + `.sha256`.
8. Updates `suryanshp1/homebrew-tap` (`Casks/slipstream.rb`) if `HOMEBREW_TAP_TOKEN` is set.
9. Dispatches `release_published` to `suryanshp1/SlipStream-web` if `WEB_DISPATCH_TOKEN` is set.

---

## 4. Required GitHub Actions Secrets

| Secret Name | Purpose |
| :--- | :--- |
| `HOMEBREW_TAP_TOKEN` | Fine-grained PAT (`Contents: write`) for `suryanshp1/homebrew-tap` |
| `WEB_DISPATCH_TOKEN` | Fine-grained PAT (`Contents: read`, `Actions: write`) for `suryanshp1/SlipStream-web` |
| `APPLE_CERTIFICATE_P12_BASE64` | *(Optional)* Base64-encoded Developer ID Application `.p12` |
| `APPLE_CERTIFICATE_PASSWORD` | *(Optional)* Password for the `.p12` export |
| `APPLE_SIGNING_IDENTITY` | *(Optional)* e.g. `Developer ID Application: Your Name (TEAMID)` |
| `APPLE_API_KEY_P8_BASE64` | *(Optional)* Base64-encoded App Store Connect `.p8` key |
| `APPLE_API_KEY_ID` | *(Optional)* App Store Connect Key ID |
| `APPLE_API_ISSUER` | *(Optional)* App Store Connect Issuer UUID |

---

## 5. Post-Release Smoke Test

```bash
shasum -a 256 -c Slipstream_X.Y.Z_aarch64.dmg.sha256
hdiutil attach Slipstream_X.Y.Z_aarch64.dmg -nobrowse -readonly
codesign --verify --deep --strict --verbose=2 /Volumes/Slipstream/Slipstream.app
hdiutil detach /Volumes/Slipstream
# If notarized with Developer ID:
# spctl -a -vvv -t open --context context:primary-signature Slipstream_X.Y.Z_aarch64.dmg

brew tap suryanshp1/tap
brew update
brew install --cask slipstream # or: brew upgrade --cask slipstream
xattr -cr /Applications/Slipstream.app # required for ad-hoc signed builds
slipstream --help
```

Confirm `https://suryanshp1.github.io/SlipStream-web` displays `vX.Y.Z` and the `.dmg` download link resolves.

---

## 6. Hotfix / Rollback Procedure

- **If CI fails before publishing**: Fix the issue on `main`, delete the remote/local tag (`git tag -d vX.Y.Z && git push origin :refs/tags/vX.Y.Z`), re-tag, and push.
- **If a broken release is already published**: Never overwrite an existing public tag. Mark the GitHub Release as *Pre-release* or add a warning, revert or fix on `main`, and release `vX.Y.(Z+1)`.
