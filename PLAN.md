# Slipstream Release, Homebrew & Web Distribution Plan

**App Repository:** `https://github.com/suryanshp1/SlipStream-app`  
**Web & Docs Repository:** `https://github.com/suryanshp1/SlipStream-web`  
**Target Platform:** macOS 13.0+ (Ventura) on Apple Silicon (`aarch64-apple-darwin`)

---

## Current State & Gaps Found

Before executing this plan, note the exact gaps identified in the current repository:

1. **`packaging/homebrew/slipstream.rb`**:
   - Still references `https://github.com/slipstream-bt/slipstream` instead of `https://github.com/suryanshp1/SlipStream-app`.
   - Uses `sha256 :no_check` (rejected by official `homebrew/homebrew-cask` and insecure for users).
   - Expects `Slipstream.app/Contents/MacOS/slipstream-cli`, which is bundled by `scripts/build-dmg.sh` but **not** by the current GitHub Actions workflow.
2. **`.github/workflows/release-macos.yml`**:
   - Runs `npx tauri build --target aarch64-apple-darwin` directly instead of `scripts/build-dmg.sh`, so `slipstream-cli` is never built or bundled into `Slipstream.app`.
   - Does not import an Apple Developer ID `.p12` certificate into a temporary macOS keychain, so `codesign` will fail in CI.
   - Expects `APPLE_API_KEY_P8_PATH` as a file path, whereas GitHub Secrets must be decoded from base64 to a temp file at runtime.
   - Has **no step to create a GitHub Release or upload** the `.dmg` and `.sha256` assets.
   - Does not update the Homebrew Cask or notify `SlipStream-web` on new releases.
3. **`SlipStream-web`**:
   - Repository needs to be scaffolded as an Astro static site (`output: 'static'`) for documentation and direct `.dmg` / Homebrew downloads.

---

## 1. Adding Slipstream to Homebrew

Because Slipstream is distributed without an Apple Developer ID or Mac App Store account, use **Tier 1 (Personal Tap)**. **Tier 2 (`homebrew/homebrew-cask`)** is deferred until Apple Developer ID signing & notarization are ever added.

### Tier 1: Personal Homebrew Tap (`suryanshp1/homebrew-tap`) — Active Target

1. **Create repository** `https://github.com/suryanshp1/homebrew-tap` with a `Casks/` directory.
2. **Keep `packaging/homebrew/slipstream.rb`** in `SlipStream-app` synced to `Casks/slipstream.rb` in `homebrew-tap`:
   - `url`: `https://github.com/suryanshp1/SlipStream-app/releases/download/v#{version}/Slipstream_#{version}_aarch64.dmg`
   - `homepage`: `https://suryanshp1.github.io/SlipStream-web`
   - Real `sha256` from `Slipstream_<version>_aarch64.dmg.sha256` (never `:no_check`).
   - Includes `depends_on arch: :arm64`, `depends_on macos: ">= :ventura"`, `app "Slipstream.app"`, `binary "#{appdir}/Slipstream.app/Contents/MacOS/slipstream-cli", target: "slipstream"`, `caveats` (for `--no-quarantine` / `xattr -cr`), and `zap trash: [...]`.
3. **User installation command** (`--no-quarantine` prevents Gatekeeper from blocking unnotarized builds):
   ```bash
   brew tap suryanshp1/tap
   brew install --cask --no-quarantine slipstream
   ```
4. **Automate tap updates**:
   - Create a fine-grained GitHub Personal Access Token (`HOMEBREW_TAP_TOKEN`) with `Contents: Read and write` scoped to `suryanshp1/homebrew-tap`.
   - Add it as a repository secret in `SlipStream-app` so the release workflow automatically updates `version` and `sha256` in `Casks/slipstream.rb` on every `v*` tag.

### Tier 2: Official `homebrew/homebrew-cask` — Deferred (Requires Apple Developer ID)

Official `homebrew/homebrew-cask` rejects unnotarized apps (`spctl` Gatekeeper checks fail without a paid Apple Developer ID + `xcrun notarytool`). Skip this tier unless you enroll in the Apple Developer Program in the future.

---

## 2. Making GitHub Actions Release Work

Update `.github/workflows/release-macos.yml` in `SlipStream-app` to fix all CI build, signing, notarization, and release upload gaps.

### Required GitHub Repository Secrets (`SlipStream-app` → Settings → Secrets and variables → Actions)

#### Automation Secrets (Recommended Now)
| Secret Name | Purpose |
| :--- | :--- |
| `HOMEBREW_TAP_TOKEN` | Fine-grained PAT (`Contents: write`) for `suryanshp1/homebrew-tap` to auto-bump `Casks/slipstream.rb` |
| `WEB_DISPATCH_TOKEN` | Fine-grained PAT (`Actions: write` / `Contents: read`) for `suryanshp1/SlipStream-web` to trigger a site rebuild on release |

#### Optional Apple Signing Secrets (Only Needed If You Enroll in Apple Developer Program Later)
| Secret Name | How to Obtain / Value |
| :--- | :--- |
| `APPLE_CERTIFICATE_P12_BASE64` | Export Developer ID Application cert + private key from Keychain Access as `.p12`, then `base64 -i cert.p12 \| pbcopy` |
| `APPLE_CERTIFICATE_PASSWORD` | Password used when exporting the `.p12` |
| `APPLE_SIGNING_IDENTITY` | Exact identity string, e.g. `Developer ID Application: Your Name (TEAMID)` |
| `APPLE_API_KEY_P8_BASE64` | App Store Connect API `.p8` key, encoded via `base64 -i AuthKey_XXXX.p8 \| pbcopy` |
| `APPLE_API_KEY_ID` | Key ID from App Store Connect |
| `APPLE_API_ISSUER` | Issuer UUID from App Store Connect |

> **Default Behavior (No Apple Account):** When `APPLE_CERTIFICATE_P12_BASE64` and `APPLE_SIGNING_IDENTITY` are unset, CI runs `./scripts/build-dmg.sh --target aarch64-apple-darwin`, which ad-hoc signs (`codesign --force --sign -`) `Slipstream.app` + `slipstream-cli`, builds `Slipstream_<version>_aarch64.dmg` + `.sha256`, and uploads them to GitHub Releases.

### Required Changes to `.github/workflows/release-macos.yml`

1. **Add Caching**:
   - `actions/setup-node@v4` with `cache: 'npm'`.
   - `Swatinem/rust-cache@v2` for fast incremental Rust builds across `crates/` and `src-tauri/`.
2. **Import `.p12` into Temporary Keychain** (when `APPLE_CERTIFICATE_P12_BASE64 != ''`):
   - Create `build.keychain`, unlock it, set `security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k ...`, and decode `APPLE_API_KEY_P8_BASE64` to `$RUNNER_TEMP/AuthKey.p8`.
   - Always clean up the temporary keychain and `.p8` file in an `if: always()` step.
3. **Delegate Packaging to `./scripts/build-dmg.sh`**:
   - Instead of calling `npx tauri build` directly, call:
     - With signing/notarizing: `./scripts/build-dmg.sh --target aarch64-apple-darwin --sign "$APPLE_SIGNING_IDENTITY" --notarize`
     - Without signing (fallback): `./scripts/build-dmg.sh --target aarch64-apple-darwin`
   - This guarantees:
     - `slipstream-cli` is compiled and copied into `Slipstream.app/Contents/MacOS/slipstream-cli`.
     - Inside-out Hardened Runtime `codesign` (never `codesign --deep`).
     - Output is always `release/Slipstream_<version>_aarch64.dmg` and `release/Slipstream_<version>_aarch64.dmg.sha256`.
4. **Verify Version Tag Matches Config**:
   - Assert `${GITHUB_REF_NAME#v}` equals `version` in `src-tauri/tauri.conf.json` so tags and `.dmg` filenames never drift.
5. **Upload to GitHub Releases**:
   - Use `softprops/action-gh-release@v2` (with `generate_release_notes: true`) uploading:
     - `release/Slipstream_*.dmg`
     - `release/Slipstream_*.dmg.sha256`
6. **Auto-Update Homebrew Tap & Trigger `SlipStream-web` Rebuild**:
   - After release upload succeeds, if `HOMEBREW_TAP_TOKEN` is set, checkout `suryanshp1/homebrew-tap`, update `version` and `sha256` in `Casks/slipstream.rb`, and push.
   - If `WEB_DISPATCH_TOKEN` is set, send a `repository_dispatch` (`event_type: release_published`) to `suryanshp1/SlipStream-web`.

---

## 3. Astro.js Static Web App (`https://github.com/suryanshp1/SlipStream-web`)

Build a fast, zero-bloat static site with **Astro 5** (`output: 'static'`) that mirrors Slipstream's native macOS aesthetic (`DESIGN.md` precision, crisp dark/light surface hierarchy, monospace technical telemetry accents) and serves both **App Downloads** and **Documentation**.

### Recommended Stack
- **Framework**: Astro 5 (`output: 'static'`)
- **Docs Engine**: `@astrojs/starlight` (or Astro Content Collections `src/content/docs/` with MDX + custom Tailwind/CSS layout for full design control)
- **Styling**: Tailwind CSS v4 or scoped CSS matching Slipstream's dark-first macOS palette (`#0B0D11` canvas, `#12161F` elevated surface, `#3B82F6` / `#22C55E` VPN-lock accent)
- **Hosting**: GitHub Pages (`https://suryanshp1.github.io/SlipStream-web` or custom domain) via `withastro/action@v3` — free, zero-config, and rebuilds automatically via `repository_dispatch` when `SlipStream-app` publishes a release.

### Repository Structure (`SlipStream-web`)

```text
SlipStream-web/
├── .github/workflows/
│   └── deploy.yml                 # Build & deploy to GitHub Pages (on push + repository_dispatch)
├── public/
│   ├── favicon.svg
│   ├── og-image.png               # Social preview card
│   └── icons/                     # App icon assets
├── src/
│   ├── content/
│   │   └── docs/
│   │       ├── getting-started.mdx
│   │       ├── installation.mdx   # DMG, Gatekeeper, Homebrew tap
│   │       ├── vpn-sentinel.mdx   # IP_BOUND_IF, utun0 filtering, DNS leak check
│   │       ├── streaming.mdx      # IINA / VLC HTTP 206 + Watch & Purge
│   │       ├── cli-automation.mdx # slipstream-cli, --headless, ipc.sock, Raycast, Shortcuts
│   │       ├── arr-integration.mdx# Sonarr, Radarr, Prowlarr, Torznab, Cardigann
│   │       ├── security.mdx       # Malware Shield, xattr quarantine, Zero Telemetry
│   │       └── release-guide.mdx  # Maintainer release runbook
│   ├── lib/
│   │   └── github.ts              # Build-time fetch of latest release from SlipStream-app API
│   ├── components/
│   │   ├── HeroDownload.astro     # Direct .dmg CTA + version badge + SHA-256 + Homebrew copy
│   │   ├── FeatureGrid.astro      # 5 core differentiators
│   │   ├── ArchitectureDiagram.astro
│   │   └── CopyCommand.astro      # One-click copy for brew / curl / cli
│   └── pages/
│       ├── index.astro            # Landing & Download page
│       ├── download.astro         # Dedicated downloads, checksums, release notes, older versions
│       └── docs/[...slug].astro   # Documentation pages
├── astro.config.mjs
└── package.json
```

### Key Features of `SlipStream-web`

1. **Build-Time + Client-Side Release Resolution (`src/lib/github.ts`)**:
   - At Astro build time, fetch `https://api.github.com/repos/suryanshp1/SlipStream-app/releases/latest` to bake the latest `version`, `.dmg` download URL, file size, release notes, and `.sha256` directly into static HTML (zero layout shift, works without JS).
   - Fallback to `https://github.com/suryanshp1/SlipStream-app/releases/latest` if rate-limited.
2. **Download Experience (`/download` & Hero)**:
   - Primary CTA: **Download for Apple Silicon (.dmg)** — direct link to `Slipstream_<version>_aarch64.dmg`.
   - Secondary CTA: Copyable `brew tap suryanshp1/tap && brew install --cask --no-quarantine slipstream`.
   - **First-Launch Gatekeeper Notice** (critical for unnotarized web `.dmg` downloads, especially on macOS 15+ Sequoia where Right-Click → Open was removed):
     - Option A (GUI): Open once → click **Done** → **System Settings → Privacy & Security → Security → Open Anyway**.
     - Option B (Terminal): `xattr -cr /Applications/Slipstream.app`.
   - Expandable **Verify SHA-256** snippet (`shasum -a 256 -c Slipstream_<version>_aarch64.dmg.sha256`).
   - Clear system requirements badge: `macOS 13.0+ (Ventura) • Apple Silicon (M1/M2/M3/M4)`.
3. **Auto-Rebuild on App Release**:
   - `.github/workflows/deploy.yml` triggers on `push` to `main` **and** `repository_dispatch: types: [release_published]`, so the download page always shows the newest version within 1–2 minutes of a release tag.

---

## 4. Release Runbook (What to Do & How to Do a Release)

Include this runbook both in `SlipStream-app` (`docs/RELEASING.md` or `CONTRIBUTING.md`) and in `SlipStream-web` (`src/content/docs/release-guide.mdx`).

### Step 1: Pre-Release Verification (Local)
Run the full test and build suite on macOS Apple Silicon:
```bash
# 1. Ensure clean working tree on main
git checkout main && git pull origin main

# 2. Run all Rust tests (core, MSE/PE, VPN net, guards, librqbit)
cargo test --workspace
cargo test -p librqbit piece_tracker

# 3. Verify frontend TypeScript/Vite bundle
npm ci
npm run build

# 4. (Optional) Dry-run local DMG packaging without signing
./scripts/build-dmg.sh --target aarch64-apple-darwin
```

### Step 2: Bump Version Consistently
Update the version string (`X.Y.Z`, e.g. `1.0.1`) in **all three** versioned manifests so the app, DMG filename, and CLI report the exact same version:
1. `src-tauri/tauri.conf.json` → `"version": "X.Y.Z"`
2. `package.json` → `"version": "X.Y.Z"`
3. `src-tauri/Cargo.toml` → `version = "X.Y.Z"` (and run `cargo check` to update `Cargo.lock`)
4. Update `CHANGELOG.md` (if present) with highlights for `vX.Y.Z`.

Commit the version bump:
```bash
git add src-tauri/tauri.conf.json package.json src-tauri/Cargo.toml Cargo.lock
git commit -m "chore(release): bump version to vX.Y.Z"
git push origin main
```

### Step 3: Tag & Trigger GitHub Actions Release
```bash
git tag -a "vX.Y.Z" -m "Release vX.Y.Z"
git push origin "vX.Y.Z"
```
This triggers `.github/workflows/release-macos.yml` on `macos-15` (Apple Silicon), which:
1. Runs `cargo test --workspace`.
2. Builds `Slipstream.app` + `slipstream-cli` via `./scripts/build-dmg.sh`.
3. Ad-hoc signs `Slipstream.app` + `slipstream-cli` inside-out (`codesign --force --sign -`) when no Apple Developer ID is configured (or Hardened Runtime + `notarytool` if Apple secrets are later added).
4. Generates `Slipstream_X.Y.Z_aarch64.dmg.sha256`.
5. Creates GitHub Release `vX.Y.Z` and attaches `.dmg` + `.sha256`.
6. Updates `suryanshp1/homebrew-tap` (`Casks/slipstream.rb`) and dispatches `SlipStream-web` rebuild.

### Step 4: Post-Release Smoke Test
1. Download `Slipstream_X.Y.Z_aarch64.dmg` and `.sha256` from `https://github.com/suryanshp1/SlipStream-app/releases/tag/vX.Y.Z`.
2. Verify checksum & ad-hoc bundle signature:
   ```bash
   shasum -a 256 -c Slipstream_X.Y.Z_aarch64.dmg.sha256
   hdiutil attach Slipstream_X.Y.Z_aarch64.dmg -nobrowse -readonly
   codesign --verify --deep --strict --verbose=2 /Volumes/Slipstream/Slipstream.app
   hdiutil detach /Volumes/Slipstream
   ```
3. Test Homebrew install:
   ```bash
   brew update
   brew install --cask --no-quarantine slipstream
   slipstream --help
   ```
4. Confirm `https://suryanshp1.github.io/SlipStream-web` (or custom domain) displays `vX.Y.Z` and the download link resolves with HTTP `200`/`302`.

### Step 5: Hotfix / Rollback Procedure
- **If CI fails before publishing**: Fix the issue on `main`, delete the remote/local tag (`git tag -d vX.Y.Z && git push origin :refs/tags/vX.Y.Z`), re-tag, and push.
- **If a broken release is already published**: Never overwrite an existing public tag. Mark the GitHub Release as *Pre-release* or add a warning, revert or fix on `main`, and cut `vX.Y.(Z+1)`.

---

## Recommended Execution Order

1. **Verify `SlipStream-app` CI & Packaging**:
   - Confirm `packaging/homebrew/slipstream.rb`, `scripts/build-dmg.sh`, and `.github/workflows/release-macos.yml` are committed and pushed.
   - Add `docs/RELEASING.md` to `SlipStream-app` (optional, or link to `PLAN.md`).
2. **Set up `suryanshp1/homebrew-tap`**:
   - Create repo with `Casks/slipstream.rb` and add `HOMEBREW_TAP_TOKEN` secret.
3. **Scaffold & Deploy `suryanshp1/SlipStream-web`**:
   - Initialize Astro 5 static site, add docs & download page wired to `SlipStream-app` releases (including `--no-quarantine` and macOS Gatekeeper first-launch instructions), add `WEB_DISPATCH_TOKEN` secret, and enable GitHub Pages.
