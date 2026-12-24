#!/usr/bin/env python3
"""Cork's Homebrew formula, written from one release.

    python3 brew/formula.py <version> <SHA256SUMS> > brew/corkcli.rb

<version> is the hook artifact version (134 for hooks-v134), and <SHA256SUMS>
that release's checksum file. The formula installs the `cork` program CI built
and signed for macOS or Linux, on Apple silicon, Intel or ARM, checked by
Homebrew against the release's own SHA-256. The release workflow runs this
after it publishes, commits the result here, and copies it into the tap
(brew/README.md).
"""
import sys

REPO = "https://github.com/corkcli/cork"

# (Homebrew's OS block, its CPU block, the release's build)
BUILDS = [
    ("on_macos", "on_arm", "cork-aarch64-apple-darwin"),
    ("on_macos", "on_intel", "cork-x86_64-apple-darwin"),
    ("on_linux", "on_arm", "cork-aarch64-unknown-linux-gnu"),
    ("on_linux", "on_intel", "cork-x86_64-unknown-linux-gnu"),
]


def sums(path):
    out = {}
    for line in open(path, encoding="utf-8"):
        parts = line.split()
        if len(parts) == 2:
            out[parts[1].lstrip("*")] = parts[0]
    return out


def formula(version, checksums):
    blocks = []
    for os_block in ("on_macos", "on_linux"):
        cpus = []
        for os_name, cpu, build in BUILDS:
            if os_name != os_block:
                continue
            sha = checksums.get(build)
            if not sha:
                raise SystemExit(f"{build} is not in SHA256SUMS")
            cpus.append(
                f"    {cpu} do\n"
                f'      url "{REPO}/releases/download/hooks-v{version}/{build}"\n'
                f'      sha256 "{sha}"\n'
                f"    end"
            )
        blocks.append(f"  {os_block} do\n" + "\n".join(cpus) + "\n  end")
    return f'''# Cork for every repo on this machine, from Homebrew. Written by
# brew/formula.py from hooks-v{version}'s SHA256SUMS; the release workflow writes
# it again on every release. Edit formula.py, not this file.
class Corkcli < Formula
  desc "Coordination for several AI coding agents, and the people running them"
  homepage "https://corkcli.com"
  version "{version}"
  license all_of: ["MIT", "FSL-1.1-MIT"]

{chr(10).join(blocks)}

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
    assert_match "cork", shell_output("#{{bin}}/cork --version")
  end
end
'''


if __name__ == "__main__":
    if len(sys.argv) != 3 or not sys.argv[1].isdigit():
        raise SystemExit(__doc__)
    sys.stdout.write(formula(sys.argv[1], sums(sys.argv[2])))
