"""Install the native `cork` program, the way `npx corkcli` and
`corkcli.com/install.sh` do, for people who have Python but no Node.

The same verified path as the npm package: read the release index at
``<server>/artifacts/hooks``, download this platform's build, check it
against its SHA-256 and against the Ed25519 signature CI made with Cork's
release key (the same key the program checks its own updates with), put it
in ``~/.cork/bin``, then run ``cork install``, which connects Claude
Code, Codex and Cursor. Nothing is installed when either check fails.

A machine set up before the rename keeps ``~/.collide/bin``: the program is
written there as both ``cork`` and ``collide``, so old PATH entries and
scripts keep working and ``cork`` works too.
"""

from __future__ import annotations

import base64
import hashlib
import json
import os
import platform
import subprocess
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional, Sequence, Tuple

import httpx

from . import _config, _ed25519
from ._config import env
from ._version import __version__

DEFAULT_INSTALL_SERVER = "https://mcp.corkcli.com"
# CI's release-signing key; the program checks its own updates against the same one
SIGNING_KEY = "17092e6d5632783f1d9b08fc134b0343c7e67b4a4b42feb52df6ca295f325ef8"
USER_AGENT = f"cork-sdk-python/{__version__}"


class InstallError(Exception):
    """The install stopped; nothing half-installed was left in place."""


def _home() -> Path:
    return _config.home()


def bin_dir() -> Path:
    """~/.cork/bin, or ~/.collide/bin on a machine set up before the rename."""
    return _config.data_dir() / "bin"


def _exe(name: str) -> str:
    return name + ".exe" if sys.platform == "win32" else name


def program_path() -> Path:
    return bin_dir() / _exe("cork")


def legacy_program_path() -> Path:
    """The pre-rename name, kept beside `cork` where it already was."""
    return bin_dir() / _exe("collide")


def target() -> str:
    """This machine's build target, named the way Cork's releases name it."""
    machine = platform.machine().lower()
    arch = {"arm64": "aarch64", "aarch64": "aarch64", "x86_64": "x86_64", "amd64": "x86_64"}.get(machine)
    if sys.platform == "darwin":
        system = "apple-darwin"
    elif sys.platform.startswith("linux"):
        system = "unknown-linux-gnu"
    elif sys.platform == "win32":
        system = "pc-windows-msvc"
    else:
        system = None
    if not arch or not system:
        raise InstallError(f"there is no build for {sys.platform}-{machine} yet.")
    return f"{arch}-{system}"


def verify_signature(statement: str, signature_b64: str) -> bool:
    try:
        signature = base64.b64decode(signature_b64, validate=True)
    except (ValueError, TypeError):
        return False
    return _ed25519.verify(bytes.fromhex(SIGNING_KEY), statement.encode(), signature)


def pick_build(index: Dict[str, Any], triple: str) -> Tuple[int, Dict[str, Any]]:
    """This platform's build from the release index. While a release's builds
    are still on their way, the version before (every installed copy then
    updates from it by itself)."""
    version = index.get("version")
    build = next((b for b in index.get("free_builds") or [] if b.get("target") == triple), None)
    previous = index.get("previous") or {}
    if build is None and previous:
        build = next((b for b in previous.get("free_builds") or [] if b.get("target") == triple), None)
        if build is not None:
            version = previous.get("version")
    if build is None or not isinstance(version, int):
        raise InstallError(f"there is no build for {triple} in release v{index.get('version')} yet; try again in a few minutes.")
    return version, build


def check_download(data: bytes, triple: str, version: int, build: Dict[str, Any]) -> str:
    digest = hashlib.sha256(data).hexdigest()
    if digest != build.get("sha256"):
        raise InstallError("the download did not match its checksum, so nothing was installed.")
    sig = build.get("sig")
    # the signed statement's wording is the release format CI signs; it keeps the old name
    if not sig or not verify_signature(f"collide {triple} v{version} sha256:{digest}", sig):
        raise InstallError("the download is not signed by Cork's release key, so nothing was installed.")
    return digest


def download_verified(server: Optional[str] = None, http: Optional[httpx.Client] = None) -> Tuple[int, str, bytes]:
    """The verified program bytes for this machine: (version, target, bytes)."""
    base = (server or env("INSTALL_SERVER") or DEFAULT_INSTALL_SERVER).rstrip("/")
    triple = target()
    own = http is None
    client = http or httpx.Client(timeout=httpx.Timeout(30.0, read=300.0), follow_redirects=True)
    try:
        try:
            response = client.get(f"{base}/artifacts/hooks", headers={"user-agent": USER_AGENT})
            response.raise_for_status()
            index = response.json()
        except (httpx.HTTPError, ValueError) as err:
            raise InstallError(f"could not reach Cork's releases ({err}). Check your connection and run it again.") from err
        version, build = pick_build(index, triple)
        try:
            download = client.get(str(build["url"]), headers={"user-agent": USER_AGENT})
            download.raise_for_status()
        except httpx.HTTPError as err:
            raise InstallError(f"the download failed ({err}). Run it again.") from err
        check_download(download.content, triple, version, build)
        return version, triple, download.content
    finally:
        if own:
            client.close()


def _write(program: Path, data: bytes) -> None:
    program.parent.mkdir(parents=True, exist_ok=True)
    staged = program.with_name(program.name + ".part")
    staged.write_bytes(data)
    staged.chmod(0o755)
    if program.exists():
        # a running copy on Windows cannot be replaced, only renamed aside
        try:
            os.replace(program, program.with_name(program.name + ".old"))
        except OSError:
            pass
    os.replace(staged, program)


def place(data: bytes) -> Path:
    """Write the program into ~/.cork/bin through a staged file, so a
    failed write never leaves a broken `cork` behind. In a pre-rename
    ~/.collide/bin the same bytes also refresh `collide` there."""
    program = program_path()
    _write(program, data)
    legacy = legacy_program_path()
    if bin_dir().parent.name == ".collide" or legacy.exists():
        _write(legacy, data)
    return program


def add_to_path(directory: Path) -> str:
    """`cork` by name in every new terminal: its bin folder joins PATH once."""
    if env("NO_MODIFY_PATH") == "1":
        return ""
    if sys.platform == "win32":
        # the user's own PATH, read and written through PowerShell (setx truncates long values)
        script = (
            "$p=[Environment]::GetEnvironmentVariable('Path','User'); if(-not $p){$p=''}; "
            f"if(($p -split ';') -notcontains '{directory}'){{[Environment]::SetEnvironmentVariable('Path',"
            f"($p.TrimEnd(';')+';{directory}').TrimStart(';'),'User'); 'added'}}"
        )
        try:
            out = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True)
        except OSError:
            return ""
        return "your user PATH" if "added" in (out.stdout or "") else ""
    shell = os.environ.get("SHELL", "")
    if shell.endswith("/zsh"):
        files = [".zshrc"]
    elif shell.endswith("/bash"):
        files = [".bashrc", ".bash_profile"] if sys.platform == "darwin" else [".bashrc"]
    elif shell.endswith("/fish"):
        files = [".config/fish/conf.d/cork.fish"]
    else:
        files = [".profile"]
    added: List[str] = []
    home = _home()
    folder = directory.parent.name  # .cork, or .collide on a pre-rename machine
    marker = f"{folder}/bin"
    for name in files:
        path = home / name
        try:
            current = path.read_text(encoding="utf-8")
        except OSError:
            current = ""
        if marker in current:
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        line = (f'fish_add_path "$HOME/{marker}"\n' if name.endswith(".fish")
                else f'\n# Cork\nexport PATH="$HOME/{marker}:$PATH"\n')
        with path.open("a", encoding="utf-8") as handle:
            handle.write(line)
        added.append(f"~/{name}")
    return ", ".join(added)


def _linked() -> bool:
    try:
        return bool(json.loads((_config.data_dir() / "machine.json").read_text(encoding="utf-8")).get("account"))
    except (OSError, ValueError, AttributeError):
        return False


def install(args: Sequence[str] = (), server: Optional[str] = None) -> int:
    """Download, verify and set up `cork` on this machine; the exit code."""
    say = print
    no_login = "--no-login" in args or env("NO_LOGIN") == "1"
    passed = [a for a in args if a != "--no-login"]
    try:
        triple = target()
        say(f"  Downloading cork for {triple}...")
        version, triple, data = download_verified(server)
    except InstallError as err:
        print(f"Cork: {err}", file=sys.stderr)
        return 1
    say(f"  ✓ Downloaded and verified cork v{version} (SHA-256 and signature)")
    program = place(data)
    styled = {**os.environ, "CORK_STYLE": "1", "COLLIDE_STYLE": "1"}
    setup = subprocess.run([str(program), "install", *passed], env=styled)
    if setup.returncode != 0:
        return setup.returncode or 1
    # what this machine's agents spent and where they ran into each other,
    # read from their transcripts here (nothing is sent); said at the end
    subprocess.run([str(program), "history", "--scan"], env=styled, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    added = add_to_path(program.parent)
    if added:
        say(f"  ✓ Added to your PATH ({added})")
    if not no_login and sys.stdin.isatty() and sys.stdout.isatty() and not _linked():
        say("\n  Sign in (opens your browser · free · links this machine to your dashboard)")
        if subprocess.run([str(program), "login"]).returncode != 0:
            say("  Not signed in. Any time: cork login (one sign-in for hooks and MCP tools)")
    subprocess.run([str(program), "history", "--summary"], env=styled, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    say("\n  Next")
    say("    1  Open a new terminal, so the cork command works")
    say("    2  Start or restart your agent sessions: agents in the same repo now see")
    say("       each other's work and can message each other\n")
    return 0


def _is_python_shim(path: Path) -> bool:
    """A console script of this package (the `cork` or `collide` pip puts on
    PATH): forwarding to it would loop."""
    try:
        with path.open("rb") as handle:
            head = handle.read(4096)
    except OSError:
        return True
    return b"cork_sdk" in head or b"collide_sdk" in head


def find_native() -> Optional[Path]:
    """The native program: ~/.cork/bin (or a pre-rename ~/.collide/bin)
    first, where every installer puts it, then anything on PATH named `cork`
    or `collide` that is not this package's own console script."""
    home = _home()
    for own in (program_path(), legacy_program_path(),
                home / ".cork" / "bin" / _exe("cork"), home / ".collide" / "bin" / _exe("cork"),
                home / ".collide" / "bin" / _exe("collide")):
        if own.is_file() and os.access(own, os.X_OK):
            return own
    names = ("cork.exe", "cork", "collide.exe", "collide") if sys.platform == "win32" else ("cork", "collide")
    for directory in os.environ.get("PATH", "").split(os.pathsep):
        if not directory:
            continue
        for name in names:
            candidate = Path(directory) / name
            if candidate.is_file() and os.access(candidate, os.X_OK) and not _is_python_shim(candidate):
                try:
                    if Path(sys.argv[0]).resolve() == candidate.resolve():
                        continue
                except OSError:
                    pass
                return candidate
    return None
