from __future__ import annotations

from typing import Iterator, List

import pytest

from cork_sdk import AsyncCork, Cork

BASE = "https://api.test"


@pytest.fixture(autouse=True)
def clean_env(monkeypatch: pytest.MonkeyPatch, tmp_path) -> None:
    """No real token, credential file or workspace leaks into a test."""
    for name in ("TOKEN", "WORKSPACE", "BASE_URL", "API_URL", "SERVER_URL", "API_PREFIX", "HOME",
                 "STATUS_URL", "INSTALL_SERVER", "NO_MODIFY_PATH", "NO_LOGIN"):
        for prefix in ("CORK_", "COLLIDE_"):
            monkeypatch.delenv(prefix + name, raising=False)
    monkeypatch.setenv("CORK_HOME", str(tmp_path / "home"))


@pytest.fixture
def sleeps(monkeypatch: pytest.MonkeyPatch) -> List[float]:
    """Every retry and poll pause, recorded instead of slept."""
    recorded: List[float] = []
    monkeypatch.setattr("cork_sdk._http._sleep", recorded.append)

    async def fake_async_sleep(seconds: float) -> None:
        recorded.append(seconds)

    monkeypatch.setattr("cork_sdk._http._asleep", fake_async_sleep)
    # a clock that moves only by the pauses, so job deadlines pass instantly
    monkeypatch.setattr("cork_sdk._http._monotonic", lambda: 1000.0 + sum(recorded))
    return recorded


@pytest.fixture
def client(sleeps: List[float]) -> Iterator[Cork]:
    with Cork("tok_test", base_url=BASE, workspace="ws1") as c:
        yield c


@pytest.fixture
async def aclient(sleeps: List[float]):
    async with AsyncCork("tok_test", base_url=BASE, workspace="ws1") as c:
        yield c
