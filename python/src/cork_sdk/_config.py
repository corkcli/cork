"""Where the client points and who it is: base URL, token, workspace.

The token comes from, in order: the ``token=`` argument, ``CORK_TOKEN``
(or the older ``COLLIDE_TOKEN``), or the machine credential ``cork login``
saved in ``~/.cork/credentials.json`` (``~/.collide/credentials.json`` on a
machine set up before the rename). That file is only ever read, never
written, and its contents are never logged or shown in a repr.

Every setting is read through :func:`env`: ``CORK_X``, else ``COLLIDE_X``,
so machines configured before the rename keep working unchanged.
"""

from __future__ import annotations

import json
import os
from pathlib import Path
from typing import Any, Dict, List, Optional

DEFAULT_BASE_URL = "https://api.corkcli.com"
DEFAULT_API_PREFIX = "/api/v1"


def env(name: str, default: str = "") -> str:
    """``CORK_<name>``, else the pre-rename ``COLLIDE_<name>``, else
    ``default``. An empty value counts as unset."""
    for prefix in ("CORK_", "COLLIDE_"):
        value = os.environ.get(prefix + name, "").strip()
        if value:
            return value
    return default


def home() -> Path:
    """The same lookup as the hooks: CORK_HOME (or COLLIDE_HOME), then HOME,
    then USERPROFILE."""
    value = env("HOME")
    if value:
        return Path(value)
    for name in ("HOME", "USERPROFILE"):
        value = os.environ.get(name, "")
        if value:
            return Path(value)
    return Path.home()


def data_dir() -> Path:
    """~/.cork; on a machine set up before the rename (~/.collide there,
    ~/.cork not), ~/.collide, which is never moved."""
    base = home()
    new, old = base / ".cork", base / ".collide"
    if not new.exists() and old.exists():
        return old
    return new


def base_url_from_env() -> str:
    for name in ("BASE_URL", "API_URL", "SERVER_URL"):
        value = env(name)
        if value:
            return value.rstrip("/")
    return DEFAULT_BASE_URL


def credentials_path() -> Path:
    """~/.cork/credentials.json, else ~/.collide/credentials.json."""
    base = home()
    new = base / ".cork" / "credentials.json"
    old = base / ".collide" / "credentials.json"
    if not new.exists() and old.exists():
        return old
    return new


def _host_aliases(server: str) -> List[str]:
    """The same server answers as api.* and mcp.*; a token saved under one
    serves the other."""
    out = [server]
    for old, new in (("://api.", "://mcp."), ("://mcp.", "://api.")):
        if old in server:
            out.append(server.replace(old, new, 1))
    return out


def _text(value: Any) -> str:
    if value is None or value is False:
        return ""
    return value if isinstance(value, str) else json.dumps(value)


def resolve_token(creds: Any, server: str, workspace: str = "") -> str:
    """The hooks' rule, most specific first: exact server+workspace, the same
    workspace under any hostname, the bare server key and its sibling, then
    the legacy plain ``token``."""
    if not isinstance(creds, dict):
        return ""
    aliases = _host_aliases(server.rstrip("/"))
    if workspace:
        for alias in aliases:
            text = _text(creds.get(f"{alias}#{workspace}"))
            if text:
                return text
        suffix = f"#{workspace}"
        for key, value in creds.items():
            if key.endswith(suffix):
                text = _text(value)
                if text:
                    return text
    for alias in aliases:
        text = _text(creds.get(alias))
        if text:
            return text
    return _text(creds.get("token"))


def token_from_credentials(server: str, workspace: str = "", path: Optional[Path] = None) -> str:
    try:
        creds: Dict[str, Any] = json.loads((path or credentials_path()).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return ""
    return resolve_token(creds, server, workspace)


def resolve_auth(token: Optional[str], base_url: str, workspace: Optional[str]) -> str:
    if token:
        return token
    from_env = env("TOKEN")
    if from_env:
        return from_env
    return token_from_credentials(base_url, workspace or "")
