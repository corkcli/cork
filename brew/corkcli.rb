# Cork for every repo on this machine, from Homebrew. Written by
# brew/formula.py from hooks-v134's SHA256SUMS; the release workflow writes
# it again on every release. Edit formula.py, not this file.
class Corkcli < Formula
  desc "Coordination for several AI coding agents, and the people running them"
  homepage "https://corkcli.com"
  version "134"
  license all_of: ["MIT", "FSL-1.1-MIT"]

  on_macos do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v134/cork-aarch64-apple-darwin"
      sha256 "68616f413c631f2b3b9302913b3d6ec9dcec188d3dae41b55b5f7614d1be202c"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v134/cork-x86_64-apple-darwin"
      sha256 "1f47fd140708293eb0b463a99640ff53b4b3f18b594765cd112ee4d0acb43d8a"
    end
  end
  on_linux do
    on_arm do
      url "https://github.com/corkcli/cork/releases/download/hooks-v134/cork-aarch64-unknown-linux-gnu"
      sha256 "ddafb97843b2325c35d06cecbfdac1d1a5274c77d70c3cf4f20b6a97f487ac89"
    end
    on_intel do
      url "https://github.com/corkcli/cork/releases/download/hooks-v134/cork-x86_64-unknown-linux-gnu"
      sha256 "7ebbce84bcf1a9d105fe18dbe4d9971e8fa21661c3ab13b8645abecfe4134e9f"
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
