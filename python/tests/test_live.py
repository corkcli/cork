"""Against a real Cork server, read-only. Skipped unless CORK_LIVE_URL
(or CORK_LIVE_URL) is set (for example
https://collide-server-staging.up.railway.app); the token comes from
CORK_LIVE_TOKEN, else CORK_TOKEN (each with its COLLIDE_ form), else the
machine credential `cork login` saved for that server."""

from __future__ import annotations


import pytest

from cork_sdk import Cork
from cork_sdk._config import env

# read at import, before the suite's fixtures clear CORK_*/COLLIDE_* from the environment
LIVE_URL = env("LIVE_URL")
LIVE_TOKEN = env("LIVE_TOKEN") or env("TOKEN") or None
LIVE_WORKSPACE = env("LIVE_WORKSPACE") or None
# "/api" to try the SDK against a server from before /api/v1
LIVE_PREFIX = env("LIVE_API_PREFIX") or None

pytestmark = [pytest.mark.live, pytest.mark.skipif(not LIVE_URL, reason="set CORK_LIVE_URL to run against a server")]


@pytest.fixture
def live(monkeypatch: pytest.MonkeyPatch):
    # the suite points CORK_HOME at a temp dir; the live test needs the real one
    monkeypatch.delenv("CORK_HOME", raising=False)
    monkeypatch.delenv("CORK_HOME", raising=False)
    with Cork(LIVE_TOKEN, base_url=LIVE_URL, workspace=LIVE_WORKSPACE, api_prefix=LIVE_PREFIX) as client:
        yield client


def test_live_read_path(live: Cork) -> None:
    me = live.me()
    assert me.uid
    workspaces = live.workspaces.list()
    assert workspaces, "the account should belong to at least one workspace"
    workspace = live.workspace or me.workspace or workspaces[0].id
    repos = live.repos.list(workspace)
    if repos:
        activity = live.activity.get(repos[0].id, workspace)
        assert activity.repo_id
        live.costs.get(repos[0].id, workspace)
    assert live.rate_limit is None or live.rate_limit.limit is None or live.rate_limit.limit > 0
