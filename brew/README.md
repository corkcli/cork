# Cork on Homebrew

```sh
brew tap corkcli/tap
brew trust corkcli/tap        # Homebrew 7 and later load a tap's formulas once you trust it
brew install corkcli
cork install                  # set Cork up for Claude Code, Codex and Cursor
cork login                    # see your teammates' agents
```

The formula installs the same `cork` program as `npx corkcli` and
`curl -fsSL https://corkcli.com/install.sh | sh`: the build CI made and signed
for macOS or Linux (Apple silicon, Intel or ARM), checked by Homebrew against
the release's SHA-256. `cork install` then keeps Cork's own copy in
`~/.cork/bin`, which checks each update against CI's signature and updates
itself, so the agents' hooks never wait for `brew upgrade`.

## What is here

- `formula.py` writes the formula from one release:
  `python3 brew/formula.py <version> <SHA256SUMS> > brew/corkcli.rb`.
- `corkcli.rb` is the formula for the latest release. Edit `formula.py`,
  not this file.

## How it stays current

Homebrew reads formulas only from a tap: a repo named `homebrew-<name>` with
the formula in `Formula/`. Cork's tap is
[`corkcli/homebrew-tap`](https://github.com/corkcli/homebrew-tap), so
`brew tap corkcli/tap` finds it. Homebrew 7 and later load a tap's formulas
only once you trust it (`brew trust corkcli/tap`).

After every release (`.github/workflows/release.yml`, the `homebrew` job):

1. `formula.py` writes `brew/corkcli.rb` for the new version from its
   `SHA256SUMS`, and the job commits it here.
2. With the `HOMEBREW_TAP_TOKEN` secret set (a token that may push to
   `corkcli/homebrew-tap`), it copies the formula to the tap's
   `Formula/corkcli.rb`. Without it, the job stops after step 1 and the tap
   is updated by hand.

## Trying a change

```sh
brew tap-new --no-git corkcli/local
brew trust corkcli/local
cp brew/corkcli.rb "$(brew --repository corkcli/local)/Formula/"
brew install corkcli/local/corkcli && brew test corkcli/local/corkcli
brew uninstall corkcli && brew untap corkcli/local
```
