from __future__ import annotations

import json

import httpx
import pytest
import respx

from cork_sdk import Cork, ConfigError
from cork_sdk._config import resolve_token

BASE = "https://api.test"


def write_creds(tmp_path, data, folder: str = ".cork") -> None:
    path = tmp_path / "home" / folder / "credentials.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data))


@respx.mock
def test_explicit_token_is_sent_as_bearer() -> None:
    route = respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={"uid": "u1", "email": "a@b.c"}))
    with Cork("tok_arg", base_url=BASE) as client:
        me = client.me()
    assert me.uid == "u1" and me.email == "a@b.c"
    assert route.calls.last.request.headers["authorization"] == "Bearer tok_arg"
    assert route.calls.last.request.headers["user-agent"].startswith("cork-sdk-python/")


@respx.mock
def test_env_token(monkeypatch) -> None:
    monkeypatch.setenv("CORK_TOKEN", "tok_env")
    route = respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={}))
    with Cork(base_url=BASE) as client:
        client.me()
    assert route.calls.last.request.headers["authorization"] == "Bearer tok_env"


@respx.mock
def test_machine_credential_file(tmp_path) -> None:
    write_creds(tmp_path, {"token": "legacy", f"{BASE}": "server_tok", f"{BASE}#ws9": "ws_tok"})
    route = respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={}))
    with Cork(base_url=BASE, workspace="ws9") as client:
        client.me()
    assert route.calls.last.request.headers["authorization"] == "Bearer ws_tok"
    with Cork(base_url=BASE) as client:
        client.me()
    assert route.calls.last.request.headers["authorization"] == "Bearer server_tok"


def test_credential_resolution_matches_the_hooks() -> None:
    creds = {
        "token": "legacy",
        "https://mcp.corkcli.com#ws1": "mcp_ws1",
        "https://other.example#ws2": "other_ws2",
        "https://mcp.corkcli.com": "mcp_bare",
    }
    # api./mcp. are aliases of one server
    assert resolve_token(creds, "https://api.corkcli.com", "ws1") == "mcp_ws1"
    # a workspace's token under any hostname
    assert resolve_token(creds, "https://api.corkcli.com", "ws2") == "other_ws2"
    assert resolve_token(creds, "https://api.corkcli.com", "") == "mcp_bare"
    assert resolve_token(creds, "https://elsewhere.example", "") == "legacy"
    assert resolve_token("not a dict", "https://x", "") == ""


def test_no_token_is_a_clear_error() -> None:
    with pytest.raises(ConfigError, match="cork login"):
        Cork(base_url=BASE)


def test_credential_file_is_never_written_or_shown(tmp_path) -> None:
    write_creds(tmp_path, {"token": "secret_value"})
    path = tmp_path / "home" / ".cork" / "credentials.json"
    before = path.read_bytes()
    client = Cork(base_url=BASE)
    assert "secret_value" not in repr(client)
    assert "secret_value" not in repr(client._core)
    client.close()
    assert path.read_bytes() == before


def test_base_url_from_env(monkeypatch) -> None:
    monkeypatch.setenv("CORK_BASE_URL", "https://staging.example/")
    client = Cork("t")
    assert client.base_url == "https://staging.example"
    client.close()


# ---- names from before the rename keep working


@respx.mock
def test_old_env_token_still_works_and_the_new_one_wins(monkeypatch) -> None:
    monkeypatch.setenv("CORK_TOKEN", "tok_old")
    route = respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={}))
    with Cork(base_url=BASE) as client:
        client.me()
    assert route.calls.last.request.headers["authorization"] == "Bearer tok_old"
    monkeypatch.setenv("CORK_TOKEN", "tok_new")
    with Cork(base_url=BASE) as client:
        client.me()
    assert route.calls.last.request.headers["authorization"] == "Bearer tok_new"


def test_old_env_base_url_and_home(monkeypatch, tmp_path) -> None:
    monkeypatch.setenv("CORK_BASE_URL", "https://old.example/")
    monkeypatch.delenv("CORK_HOME")
    monkeypatch.setenv("CORK_HOME", str(tmp_path / "oldhome"))
    (tmp_path / "oldhome" / ".cork").mkdir(parents=True)
    (tmp_path / "oldhome" / ".cork" / "credentials.json").write_text(json.dumps({"token": "old_home_tok"}))
    client = Cork()
    assert client.base_url == "https://old.example"
    assert client._core.token == "old_home_tok"
    client.close()


@respx.mock
def test_a_pre_rename_machine_credential_is_read(tmp_path) -> None:
    write_creds(tmp_path, {"token": "from_collide_dir"}, folder=".collide")
    route = respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={}))
    with Cork(base_url=BASE) as client:
        client.me()
    assert route.calls.last.request.headers["authorization"] == "Bearer from_collide_dir"
    # once ~/.cork/credentials.json exists it is the one read
    write_creds(tmp_path, {"token": "from_cork_dir"})
    with Cork(base_url=BASE) as client:
        client.me()
    assert route.calls.last.request.headers["authorization"] == "Bearer from_cork_dir"


def test_old_class_and_error_names_are_the_new_ones() -> None:
    import cork_sdk

    assert cork_sdk.Collide is cork_sdk.Cork
    assert cork_sdk.AsyncCollide is cork_sdk.AsyncCork
    assert cork_sdk.CollideError is cork_sdk.CorkError
    assert issubclass(ConfigError, cork_sdk.CollideError)


def test_the_collide_sdk_package_is_a_warning_alias() -> None:
    import importlib
    import sys

    for name in [m for m in sys.modules if m == "collide_sdk" or m.startswith("collide_sdk.")]:
        del sys.modules[name]
    with pytest.warns(DeprecationWarning, match="cork_sdk"):
        legacy = importlib.import_module("collide_sdk")
    import cork_sdk
    from collide_sdk.errors import ConfigError as LegacyConfigError

    assert legacy.Collide is cork_sdk.Cork and legacy.Cork is cork_sdk.Cork
    assert LegacyConfigError is ConfigError
    assert importlib.import_module("collide_sdk._http") is importlib.import_module("cork_sdk._http")
