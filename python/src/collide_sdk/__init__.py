"""collide-sdk is now cork-sdk: this package is a thin alias of
:mod:`cork_sdk`, kept so code written before the rename keeps working.

``import collide_sdk`` and ``from collide_sdk.errors import ...`` give the
very same objects as ``cork_sdk`` (``Collide`` is ``cork_sdk.Cork``). New
code imports ``cork_sdk``.
"""

from __future__ import annotations

import importlib
import sys
import warnings

warnings.warn(
    "collide_sdk is now cork_sdk: `from cork_sdk import Cork` (Collide stays as an alias)",
    DeprecationWarning,
    stacklevel=2,
)

from cork_sdk import *  # noqa: E402,F401,F403
from cork_sdk import __all__, __version__  # noqa: E402,F401

# every submodule under its old dotted name, so `collide_sdk.errors`,
# `collide_sdk._http` and the rest resolve (and monkeypatch) to cork_sdk's own
for _name in ("_client", "_config", "_ed25519", "_http", "_specs", "_version",
              "cli", "errors", "install", "models"):
    _module = importlib.import_module(f"cork_sdk.{_name}")
    sys.modules[f"{__name__}.{_name}"] = _module
    setattr(sys.modules[__name__], _name, _module)

del _name, _module
