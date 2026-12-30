# Cork for every repo on this machine, from Homebrew. Written by
# brew/formula.py from hooks-v139's SHA256SUMS; the release workflow writes
# it again on every release. Edit formula.py, not this file.
class Corkcli < Formula
  desc "Coordination for several AI coding agents, and the people running them"
  homepage "https://corkcli.com"
  version "139"
  license all_of: ["MIT", "FSL-1.1-MIT"]

  on_macos do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v139/cork-aarch64-apple-darwin"
      sha256 "61af5989fe330b884a35e7c965183768075afef530173d3ae65da45260907605"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v139/cork-x86_64-apple-darwin"
      sha256 "efbe83e5be65f0af5936d48660d1001b217e4534e768168450a62f61bf8076f9"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v139/cork-aarch64-unknown-linux-gnu"
      sha256 "5b979a627680afe94932dfb8ea97bf5cef28637e233c68f9d5be92e9c8a7bf86"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v139/cork-x86_64-unknown-linux-gnu"
      sha256 "7c8dd047877eff40fdf7d50c6da773b533ddb109e91fb96946901b13feb042c8"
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
