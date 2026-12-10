cask "slipstream" do
  version "1.0.0"
  sha256 "674547965e807e13b8a6efa1c978c8d43ed5e0333bb050dc3acccc185e971d9e"

  url "https://github.com/suryanshp1/SlipStream-app/releases/download/v#{version}/Slipstream_#{version}_aarch64.dmg"
  name "Slipstream"
  desc "Native Apple Silicon BitTorrent client with Zero-Leak Smart VPN Sentinel"
  homepage "https://suryanshp1.github.io/SlipStream-web"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: ">= :ventura"

  app "Slipstream.app"
  binary "#{appdir}/Slipstream.app/Contents/MacOS/slipstream-cli", target: "slipstream"

  caveats <<~EOS
    Slipstream is ad-hoc signed (not notarized with an Apple Developer ID).
    To avoid macOS Gatekeeper blocking the app on first launch, install with:
      brew install --cask --no-quarantine slipstream

    If already installed without --no-quarantine, remove the quarantine flag:
      xattr -cr /Applications/Slipstream.app
  EOS

  zap trash: [
    "~/Library/Application Support/com.slipstream.app",
    "~/Library/Caches/com.slipstream.app",
    "~/Library/Preferences/com.slipstream.app.plist",
  ]
end
