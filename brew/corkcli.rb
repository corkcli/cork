# Cork for every repo on this machine, from Homebrew. Written by
# brew/formula.py from hooks-v138's SHA256SUMS; the release workflow writes
# it again on every release. Edit formula.py, not this file.
class Corkcli < Formula
  desc "Coordination for several AI coding agents, and the people running them"
  homepage "https://corkcli.com"
  version "138"
  license all_of: ["MIT", "FSL-1.1-MIT"]

  on_macos do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v138/cork-aarch64-apple-darwin"
      sha256 "803efe13401d9191b63b11eb8e7edd0feb592f473ed153569e25c511df0411b6"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v138/cork-x86_64-apple-darwin"
      sha256 "533bfca63194b07d7f2c151d6bb0351991686b8ab96f2dbed2a22f4286d718b5"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v138/cork-aarch64-unknown-linux-gnu"
      sha256 "c1d0c55290065a1ab05b5f4049b2c09c34bd66254fceb08c360a787c8f2e5c85"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v138/cork-x86_64-unknown-linux-gnu"
      sha256 "edb1e95194392fb763f751693c630403d7e8208b647b2b9c76f739c40508179b"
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
