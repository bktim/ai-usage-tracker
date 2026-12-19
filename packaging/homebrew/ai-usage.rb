# Homebrew cask for the macOS menu-bar app; it also puts `aiu` on your PATH. Rendered by
# the release workflow like aiu.rb and pushed to the tap as Casks/ai-usage.rb.
cask "ai-usage" do
  version "@VERSION@"
  sha256 "@SHA_APP@"

  url "https://github.com/bktim/ai-usage-tracker/releases/download/v#{version}/AI-Usage-#{version}-macos.zip"
  name "AI Usage"
  desc "Menu-bar meter for AI subscription limits (Claude, Codex, Gemini, Cursor, …)"
  homepage "https://github.com/bktim/ai-usage-tracker"

  conflicts_with formula: "aiu"
  depends_on macos: ">= :big_sur"

  app "AI Usage.app"
  binary "#{appdir}/AI Usage.app/Contents/MacOS/aiu"

  uninstall launchctl: "dev.aiu.tray",
            quit:      "dev.aiu.tray"

  # API keys pasted into the app live in the login Keychain, which zap can't reach.
  caveats <<~EOS
    Before uninstalling, run `aiu --uninstall`: it also removes the API keys you pasted into
    the app from your Keychain.
  EOS

  zap trash: [
    "~/.config/aiu",
    "~/Library/Caches/aiu",
    "~/Library/LaunchAgents/dev.aiu.tray.plist",
    "~/Library/Logs/aiu.log",
    "~/Library/Logs/aiu.log.old",
  ]
end
