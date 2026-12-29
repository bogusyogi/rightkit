cask "example-app" do
  version "1.2.3"
  sha256 "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

  url "https://github.com/example/app/releases/download/v#{version}/Example_aarch64.dmg"
  name "Example App"
  desc "Reads and marks up documents"
  homepage "https://example.com/app"

  auto_updates true
  depends_on arch: :arm64
  depends_on :macos

  app "Example App.app"
  binary "#{appdir}/Example App.app/Contents/MacOS/example-cli"
end
