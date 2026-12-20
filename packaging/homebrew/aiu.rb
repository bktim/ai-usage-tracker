# Homebrew formula for the `aiu` command line (macOS and Linux). Rendered by the release
# workflow: @VERSION@ and the @SHA_*@ placeholders are filled in, then the result is pushed
# to the tap (github.com/bktim/homebrew-tap) as Formula/aiu.rb.
class Aiu < Formula
  desc "See how much of your AI subscription limits you've used"
  homepage "https://github.com/bktim/ai-usage-tracker"
  version "@VERSION@"
  license any_of: ["MIT", "Apache-2.0"]

  # One universal binary for both architectures.
  on_macos do
    on_arm do
      url "https://github.com/bktim/ai-usage-tracker/releases/download/v@VERSION@/aiu-v@VERSION@-macos-universal.tar.gz"
      sha256 "@SHA_MACOS@"
    end
    on_intel do
      url "https://github.com/bktim/ai-usage-tracker/releases/download/v@VERSION@/aiu-v@VERSION@-macos-universal.tar.gz"
      sha256 "@SHA_MACOS@"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/bktim/ai-usage-tracker/releases/download/v@VERSION@/aiu-v@VERSION@-linux-x86_64.tar.gz"
      sha256 "@SHA_LINUX@"
    end
    on_arm do
      url "https://github.com/bktim/ai-usage-tracker/releases/download/v@VERSION@/aiu-v@VERSION@-linux-arm64.tar.gz"
      sha256 "@SHA_LINUX_ARM@"
    end
  end

  def install
    bin.install "aiu"
  end

  def caveats
    <<~EOS
      Before uninstalling, run `aiu --uninstall` to remove what aiu created: its cache and
      config, Open at Login (if you used `aiu --tray`) and API keys pasted into the
      menu-bar app.
    EOS
  end

  test do
    assert_match "aiu #{version}", shell_output("#{bin}/aiu --version")
  end
end
