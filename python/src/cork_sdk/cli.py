"""Console entry points.

``cork-sdk install``   download, verify and set up the native ``cork``
``cork-sdk <command>`` run a ``cork`` command (status, login, upgrade...)
``cork <command>``     the same: forwards to the native program, installing it first if missing

``collide-sdk`` and ``collide`` are the same entry points under the names
they had before the rename.
"""

from __future__ import annotations

import os
import subprocess
import sys
from typing import List, Optional, Sequence

from . import install as _install
from ._version import __version__

HELP = f"""cork-sdk v{__version__}: the Python client for Cork's API, and a
way to install the native cork program without Node.

  cork-sdk install              install or update cork on this machine
                                (checks SHA-256 and the release signature first)
  cork-sdk install --no-login   the same, without the browser sign-in
  cork-sdk <command>            run a cork command: status, login, upgrade, ...
  cork-sdk version              this package's version
  cork-sdk --help               this text

Once installed, `cork <command>` runs the native program directly.
Python API: `from cork_sdk import Cork`. Docs: https://corkcli.com/docs/python
"""

_SDK_NAMES = ("cork-sdk", "collide-sdk")


def _forward(program: str, args: Sequence[str]) -> int:
    argv = [program, *args]
    if sys.platform != "win32":
        sys.stdout.flush()
        sys.stderr.flush()
        os.execv(program, argv)
    return subprocess.run(argv).returncode


def _run(args: List[str], name: str) -> int:
    if args and args[0] in ("--help", "-h") and name in _SDK_NAMES:
        print(HELP, end="")
        return 0
    if args and args[0] in ("version", "--version") and name in _SDK_NAMES:
        print(__version__)
        return 0
    if not args or args[0] == "install" or (args[0].startswith("--") and name in _SDK_NAMES):
        return _install.install(args[1:] if args and args[0] == "install" else args)
    native = _install.find_native()
    if native is None:
        code = _install.install([])
        if code != 0:
            return code
        native = _install.find_native()
        if native is None:
            print("Cork: cork was installed but could not be found; open a new terminal.", file=sys.stderr)
            return 1
    return _forward(str(native), args)


def main(argv: Optional[Sequence[str]] = None) -> int:
    """`cork-sdk ...` (and `collide-sdk ...`)"""
    return _run(list(sys.argv[1:] if argv is None else argv), "cork-sdk")


def cork_main(argv: Optional[Sequence[str]] = None) -> int:
    """`cork ...`: the native program when there is one. Its own `install`
    and everything else go to it; with none installed yet, install first."""
    args = list(sys.argv[1:] if argv is None else argv)
    native = _install.find_native()
    if native is not None:
        return _forward(str(native), args)
    return _run(args, "cork")


# the pre-rename name of the same entry point
collide_main = cork_main


def _entry() -> None:  # pragma: no cover
    sys.exit(main())


def _cork_entry() -> None:  # pragma: no cover
    sys.exit(cork_main())


# console scripts installed by collide-sdk before the rename point here
_collide_entry = _cork_entry
