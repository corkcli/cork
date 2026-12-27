# Cork for every repo on this machine, from Homebrew. Written by
# brew/formula.py from hooks-v137's SHA256SUMS; the release workflow writes
# it again on every release. Edit formula.py, not this file.
class Corkcli < Formula
  desc "Coordination for several AI coding agents, and the people running them"
  homepage "https://corkcli.com"
  version "137"
  license all_of: ["MIT", "FSL-1.1-MIT"]

  on_macos do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v137/cork-aarch64-apple-darwin"
      sha256 "2d671370f5c7a4d48e0de7c3c9cf366f089f91204e60e0172cf731ab640a4377"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v137/cork-x86_64-apple-darwin"
      sha256 "d1fc887347b65ed9fc03ad2358f89fc066c487605d59009baf7f75900b9b900c"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v137/cork-aarch64-unknown-linux-gnu"
      sha256 "de478e82757a2f65b709e4a2dfc86fdfa3f4effc06520c5146324186f8cb5232"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v137/cork-x86_64-unknown-linux-gnu"
      sha256 "28fc212eb8100a2103dd00b6d5fad884bc3f9f8b22d506dd31ba0c3e26206c41"
    end
  end

  def install
    # the release's build, under the name every agent tool calls
    bin.install Dir["cork-*"].first => "cork"
  end

  def caveats
    <<~EOS
      Set Cork up for Claude Code, Codex and Cursor on this machine:
        cork install
      It keeps its own copy in ~/.cork/bin, which updates itself, and adds
      it to your PATH. Then sign in to see your teammates' agents:
        cork login
    EOS
  end

  test do
    assert_match "cork", shell_output("#{bin}/cork --version")
  end
end
