cask "slipstream" do
  version "1.0.0"
  sha256 "8840d2eb3a08ba33fbce62ecf6ea4f33418a489e647df2227d7b4477b42c6d0c"

  url "https://github.com/suryanshp1/SlipStream-app/releases/download/v#{version}/Slipstream_#{version}_aarch64.dmg"
  name "Slipstream"
  desc "Native Apple Silicon BitTorrent client with Zero-Leak Smart VPN Sentinel"
  homepage "https://suryanshp1.github.io/SlipStream-web"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on arch: :arm64
  depends_on macos: :ventura

  app "Slipstream.app"
  binary "#{appdir}/Slipstream.app/Contents/MacOS/slipstream-cli", target: "slipstream"

  uninstall quit: "com.slipstream.app"

  zap trash: [
    "~/Library/Application Support/com.slipstream.app",
    "~/Library/Caches/com.slipstream.app",
    "~/Library/Preferences/com.slipstream.app.plist",
    "~/Library/Saved Application State/com.slipstream.app.savedState",
  ]

  caveats <<~EOS
    Slipstream is ad-hoc signed (not notarized with an Apple Developer ID).
    If macOS Gatekeeper blocks #{token} on first launch, remove the quarantine attribute:
      xattr -cr #{appdir}/Slipstream.app

    Or open Slipstream once, click Done, then allow it under:
      System Settings -> Privacy & Security -> Security -> Open Anyway
  EOS
end
