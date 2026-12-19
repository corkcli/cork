"""The installer's verified download path, offline: the release index is
mocked, and builds are signed in the test with a throwaway key."""

from __future__ import annotations

import base64
import hashlib
import os
import stat
import sys

import httpx
import pytest
import respx

from cork_sdk import _ed25519, cli
from cork_sdk import install as inst

SERVER = "https://releases.test"


# ---- a minimal RFC 8032 signer, test-only (the package only verifies)


def _encode(point) -> bytes:
    x, y, z, _ = point
    zi = pow(z, _ed25519._P - 2, _ed25519._P)
    x, y = x * zi % _ed25519._P, y * zi % _ed25519._P
    return (y | ((x & 1) << 255)).to_bytes(32, "little")


def keypair(seed: bytes):
    h = hashlib.sha512(seed).digest()
    a = int.from_bytes(h[:32], "little")
    a &= (1 << 254) - 8
    a |= 1 << 254
    public = _encode(_ed25519._mul(a, _ed25519._BASE))
    return a, h[32:], public


def sign(seed: bytes, message: bytes) -> bytes:
    a, prefix, public = keypair(seed)
    r = int.from_bytes(hashlib.sha512(prefix + message).digest(), "little") % _ed25519._L
    big_r = _encode(_ed25519._mul(r, _ed25519._BASE))
    k = int.from_bytes(hashlib.sha512(big_r + public + message).digest(), "little") % _ed25519._L
    return big_r + ((r + k * a) % _ed25519._L).to_bytes(32, "little")


SEED = b"\x07" * 32


@pytest.fixture
def test_key(monkeypatch):
    monkeypatch.setattr(inst, "SIGNING_KEY", keypair(SEED)[2].hex())


def build_for(data: bytes, triple: str, version: int, *, sig_ok: bool = True) -> dict:
    digest = hashlib.sha256(data).hexdigest()
    statement = f"collide {triple} v{version} sha256:{digest}".encode()
    signature = sign(SEED if sig_ok else b"\x09" * 32, statement)
    return {"target": triple, "sha256": digest, "sig": base64.b64encode(signature).decode(),
            "url": f"{SERVER}/artifacts/free/v/{version}/{triple}"}


def test_rfc8032_vector_1() -> None:
    public = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    signature = bytes.fromhex(
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b")
    assert _ed25519.verify(public, b"", signature)
    assert not _ed25519.verify(public, b"x", signature)
    assert not _ed25519.verify(public, b"", signature[:63] + b"\x00")


def test_the_release_key_verifies_a_real_release_statement() -> None:
    # collide v80, aarch64-apple-darwin, as published in the release index
    statement = "collide aarch64-apple-darwin v80 sha256:68896a47dadf9524425bf9d0d84d3d9807a184f9f6462f74b527567d7d64f347"
    signature = "MAs/441xmgPvTJs3soD00VH1X85vmKWJqeCXGqq7JkFanshm6xgkrnQGb/pmbJtwnw7ZQmZmPal4zUxRFxdUCg=="
    assert inst.verify_signature(statement, signature)
    assert not inst.verify_signature(statement.replace("v80", "v81"), signature)
    assert not inst.verify_signature(statement, "not base64!")


def test_pick_build_falls_back_to_the_previous_release() -> None:
    index = {"version": 81, "free_builds": [], "previous": {"version": 80, "free_builds": [{"target": "t", "url": "u"}]}}
    assert inst.pick_build(index, "t") == (80, {"target": "t", "url": "u"})
    with pytest.raises(inst.InstallError, match="no build"):
        inst.pick_build(index, "other")


@respx.mock
def test_download_verified_accepts_a_signed_build(test_key, monkeypatch) -> None:
    monkeypatch.setattr(inst, "target", lambda: "x86_64-unknown-linux-gnu")
    data = b"\x7fELF fake collide"
    respx.get(f"{SERVER}/artifacts/hooks").mock(return_value=httpx.Response(200, json={
        "version": 80, "free_builds": [build_for(data, "x86_64-unknown-linux-gnu", 80)]}))
    respx.get(f"{SERVER}/artifacts/free/v/80/x86_64-unknown-linux-gnu").mock(return_value=httpx.Response(200, content=data))
    assert inst.download_verified(SERVER) == (80, "x86_64-unknown-linux-gnu", data)


@respx.mock
def test_download_rejects_a_checksum_mismatch(test_key, monkeypatch) -> None:
    monkeypatch.setattr(inst, "target", lambda: "t")
    respx.get(f"{SERVER}/artifacts/hooks").mock(return_value=httpx.Response(200, json={
        "version": 80, "free_builds": [build_for(b"the real one", "t", 80)]}))
    respx.get(f"{SERVER}/artifacts/free/v/80/t").mock(return_value=httpx.Response(200, content=b"tampered"))
    with pytest.raises(inst.InstallError, match="checksum"):
        inst.download_verified(SERVER)


@respx.mock
def test_download_rejects_a_foreign_signature(test_key, monkeypatch) -> None:
    monkeypatch.setattr(inst, "target", lambda: "t")
    data = b"bytes"
    respx.get(f"{SERVER}/artifacts/hooks").mock(return_value=httpx.Response(200, json={
        "version": 80, "free_builds": [build_for(data, "t", 80, sig_ok=False)]}))
    respx.get(f"{SERVER}/artifacts/free/v/80/t").mock(return_value=httpx.Response(200, content=data))
    with pytest.raises(inst.InstallError, match="not signed"):
        inst.download_verified(SERVER)


@respx.mock
def test_unreachable_releases(monkeypatch) -> None:
    monkeypatch.setattr(inst, "target", lambda: "t")
    respx.get(f"{SERVER}/artifacts/hooks").mock(return_value=httpx.Response(503))
    with pytest.raises(inst.InstallError, match="could not reach"):
        inst.download_verified(SERVER)


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX shell script stands in for the program")
def test_place_then_install_runs_cork_install(tmp_path, monkeypatch) -> None:
    monkeypatch.setenv("CORK_NO_MODIFY_PATH", "1")
    monkeypatch.setattr(inst, "download_verified", lambda server=None: (80, "t", b""))
    log = tmp_path / "ran.txt"
    script = f"#!/bin/sh\necho \"$@\" >> {log}\n".encode()
    monkeypatch.setattr(inst, "download_verified", lambda server=None: (80, "t", script))
    monkeypatch.setattr(inst, "target", lambda: "t")
    assert inst.install(["--no-login", "--yes"]) == 0
    program = inst.program_path()
    assert program.is_file() and os.stat(program).st_mode & stat.S_IXUSR
    # the install, then what the agents' transcripts show: read while
    # installing, said at the end
    assert log.read_text().splitlines() == ["install --yes", "history --scan", "history --summary"]


@pytest.mark.skipif(sys.platform == "win32", reason="POSIX shell script stands in for the program")
def test_cork_forwards_to_the_native_program(tmp_path, monkeypatch) -> None:
    log = tmp_path / "ran.txt"
    program = inst.program_path()
    program.parent.mkdir(parents=True)
    program.write_text(f"#!/bin/sh\necho \"$@\" > {log}\n")
    program.chmod(0o755)
    calls = []
    monkeypatch.setattr(cli, "_forward", lambda path, args: calls.append((path, list(args))) or 0)
    assert cli.cork_main(["status", "--json"]) == 0
    assert calls == [(str(program), ["status", "--json"])]
    calls.clear()
    assert cli.main(["login"]) == 0
    assert calls == [(str(program), ["login"])]
    calls.clear()
    assert cli.collide_main(["status"]) == 0, "the pre-rename entry point still forwards"
    assert calls == [(str(program), ["status"])]


def test_find_native_skips_this_packages_own_shim(tmp_path, monkeypatch) -> None:
    shim_dir = tmp_path / "venv-bin"
    shim_dir.mkdir()
    for name, body in (("cork", "from cork_sdk.cli import _cork_entry\n_cork_entry()\n"),
                       ("collide", "from collide_sdk.cli import _collide_entry\n_collide_entry()\n")):
        shim = shim_dir / name
        shim.write_text("#!/usr/bin/python\n" + body)
        shim.chmod(0o755)
    monkeypatch.setenv("PATH", str(shim_dir))
    assert inst.find_native() is None


def test_a_new_machine_installs_cork_under_dot_cork(tmp_path) -> None:
    program = inst.place(b"bytes")
    assert program == tmp_path / "home" / ".cork" / "bin" / ("cork.exe" if sys.platform == "win32" else "cork")
    assert program.read_bytes() == b"bytes"
    assert not (tmp_path / "home" / ".collide").exists()


def test_a_pre_rename_machine_keeps_dot_collide_and_gains_cork(tmp_path) -> None:
    exe = ".exe" if sys.platform == "win32" else ""
    old_bin = tmp_path / "home" / ".collide" / "bin"
    old_bin.mkdir(parents=True)
    (old_bin / f"collide{exe}").write_bytes(b"old")
    program = inst.place(b"new")
    assert program == old_bin / f"cork{exe}"
    assert program.read_bytes() == b"new"
    assert (old_bin / f"collide{exe}").read_bytes() == b"new", "the old name is refreshed in place"
    assert not (tmp_path / "home" / ".cork").exists(), "~/.collide is never moved"


@pytest.mark.skipif(sys.platform == "win32", reason="shell rc files")
def test_path_line_names_the_folder_in_use(tmp_path, monkeypatch) -> None:
    monkeypatch.setenv("SHELL", "/bin/zsh")
    home = tmp_path / "home"
    assert inst.add_to_path(home / ".cork" / "bin") == "~/.zshrc"
    assert 'export PATH="$HOME/.cork/bin:$PATH"' in (home / ".zshrc").read_text()
    assert inst.add_to_path(home / ".cork" / "bin") == "", "added once"
    (home / ".zshrc").write_text('export PATH="$HOME/.collide/bin:$PATH"\n')
    assert inst.add_to_path(home / ".collide" / "bin") == "", "a pre-rename PATH line already covers it"


def test_help_installs_nothing(capsys, monkeypatch) -> None:
    monkeypatch.setattr(inst, "install", lambda *a, **k: pytest.fail("help must not install"))
    assert cli.main(["--help"]) == 0
    assert "cork-sdk install" in capsys.readouterr().out
    assert cli._run(["--help"], "collide-sdk") == 0
    assert "cork-sdk install" in capsys.readouterr().out
    assert cli.main(["version"]) == 0
