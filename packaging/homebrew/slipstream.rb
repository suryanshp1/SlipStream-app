cask "slipstream" do
  version "1.0.0"
  sha256 :no_check

  url "https://github.com/slipstream-bt/slipstream/releases/download/v#{version}/Slipstream_#{version}_aarch64.dmg"
  name "Slipstream"
  desc "Native Apple Silicon BitTorrent client with Zero-Leak Smart VPN Sentinel"
  homepage "https://github.com/slipstream-bt/slipstream"

  depends_on arch: :arm64
  depends_on macos: ">= :ventura"

  app "Slipstream.app"
  binary "#{appdir}/Slipstream.app/Contents/MacOS/slipstream-cli", target: "slipstream"

  zap trash: [
    "~/Library/Application Support/com.slipstream.app",
    "~/Library/Caches/com.slipstream.app",
    "~/Library/Preferences/com.slipstream.app.plist",
  ]
end
