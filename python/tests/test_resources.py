from __future__ import annotations

import json

import httpx
import pytest
import respx

from cork_sdk import AsyncCork, Cork, ConfigError

BASE = "https://api.test"
REPO = "github.com/acme/api"
ENC = "github.com%2Facme%2Fapi"


@respx.mock
def test_workspace_comes_from_me_when_not_given(sleeps) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={"uid": "u", "workspace": "wsX"}))
    repos = respx.get(f"{BASE}/api/v1/workspaces/wsX/repos").mock(return_value=httpx.Response(200, json={
        "repos": [REPO, "github.com/acme/web"], "added": {REPO: {"by": "ana@acme.dev", "auto": False, "ts": 10.0}}}))
    with Cork("t", base_url=BASE) as client:
        listed = client.repos.list()
        client.repos.list()
    assert [r.id for r in listed] == [REPO, "github.com/acme/web"]
    assert listed[0].added_by == "ana@acme.dev" and listed[0].added == 10.0
    assert repos.call_count == 2


@respx.mock
def test_several_workspaces_need_a_choice(sleeps) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={"uid": "u"}))
    respx.get(f"{BASE}/api/v1/workspaces").mock(return_value=httpx.Response(200, json={"workspaces": [{"id": "a"}, {"id": "b"}]}))
    with Cork("t", base_url=BASE) as client:
        with pytest.raises(ConfigError, match="workspace="):
            client.repos.list()


@respx.mock
def test_activity_encodes_the_repo_and_types_sessions(client: Cork) -> None:
    route = respx.get(f"{BASE}/api/v1/activity/{ENC}").mock(return_value=httpx.Response(200, json={
        "repo_id": REPO,
        "workspaces": [{"user": "ana@acme.dev", "session": "s1", "agent": "claude-code", "branch": "main",
                        "current_path": "api/app.py", "live": True, "tokens_total": 1200, "workers": 2}],
        "intents": [{"path": "api/app.py"}],
    }))
    activity = client.activity.get(REPO)
    assert route.calls.last.request.url.params["workspace"] == "ws1"
    assert activity.repo_id == REPO
    s = activity.sessions[0]
    assert (s.user, s.agent, s.live, s.tokens_total, s.workers) == ("ana@acme.dev", "claude-code", True, 1200, 2)
    assert activity["intents"] == [{"path": "api/app.py"}]


@respx.mock
def test_recall_and_decisions(client: Cork) -> None:
    recall = respx.post(f"{BASE}/api/v1/memory/recall").mock(return_value=httpx.Response(200, json={
        "memories": [{"id": "n1", "fact": "retry is idempotent", "owner": "ana", "tags": ["api"], "confidence": 0.8,
                      "anchor": {"kind": "symbol", "path": "api/retry.py", "symbol": "send"}}],
        "total_matched": 1}))
    respx.get(f"{BASE}/api/v1/workspaces/ws1/decisions").mock(return_value=httpx.Response(200, json={
        "decisions": [{"id": "d1", "kind": "decision", "fact": "no ORMs", "anchor": {"kind": "dir", "path": "db"}}]}))
    found = client.notes.recall(REPO, "retry", tags=["api"], limit=5)
    assert json.loads(recall.calls.last.request.content) == {"repo_id": REPO, "query": "retry", "tags": ["api"], "limit": 5}
    note = found.notes[0]
    assert (note.id, note.anchor, note.author, note.confidence, found.total_matched) == (
        "n1", "api/retry.py::send", "ana", 0.8, 1)
    decision = client.notes.decisions(REPO)[0]
    assert (decision.kind, decision.fact, decision.anchor) == ("decision", "no ORMs", "db/")


@respx.mock
def test_money_and_graph(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/savings/{ENC}").mock(return_value=httpx.Response(200, json={
        "days": 7.0, "totals": {"tokens_saved": 5000, "est_usd": 1.25, "messages": 12}, "by_source": {"map": {}}}))
    respx.get(f"{BASE}/api/v1/costs/{ENC}").mock(return_value=httpx.Response(200, json={
        "window_days": 7.0, "total_tokens": 90000, "est_usd": 3.5, "by_model": {"m": 90000}, "turns": 40}))
    respx.get(f"{BASE}/api/v1/workspaces/ws1/waste").mock(return_value=httpx.Response(200, json={
        "weeks": 4, "current_week": "2026-W42", "totals": {"stale_writes_blocked": {"total": 3}}, "series": [{}]}))
    respx.get(f"{BASE}/api/v1/graph/{ENC}").mock(return_value=httpx.Response(200, json={
        "nodes": [{"id": "a.py::f", "label": "f", "type": "function", "source_file": "a.py"}],
        "edges": [{"source": "a.py::f", "target": "b.py::g", "relation": "calls"}], "truncated": False}))
    savings = client.savings.get(REPO, days=7)
    assert (savings.tokens_saved, savings.est_usd, savings.messages) == (5000, 1.25, 12)
    costs = client.costs.get(REPO)
    assert (costs.total_tokens, costs.est_usd, costs.turns, costs.by_model) == (90000, 3.5, 40, {"m": 90000})
    waste = client.waste.get(weeks=4)
    assert waste.weeks == 4 and waste.totals["stale_writes_blocked"]["total"] == 3
    graph = client.graph.get(REPO)
    assert graph.nodes[0].source_file == "a.py" and graph.edges[0].relation == "calls"


@respx.mock
def test_messages_list_and_inbox(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/workspaces/ws1/messages").mock(return_value=httpx.Response(200, json={
        "ok": True, "messages": [{"id": "m1", "from": "ana", "to": "", "message": "rebasing now", "ts": 5.0}]}))
    inbox = respx.post(f"{BASE}/api/v1/inbox").mock(return_value=httpx.Response(200, json={"messages": []}))
    messages = client.messages.list(REPO, since=1.0)
    assert (messages[0].sender, messages[0].text, messages[0].ts) == ("ana", "rebasing now", 5.0)
    assert client.inbox.list(REPO, session="s1") == []
    assert json.loads(inbox.calls.last.request.content) == {"repo_id": REPO, "session": "s1"}


@respx.mock
def test_request_escape_hatch_and_prefix(sleeps) -> None:
    respx.get(f"{BASE}/api/v1/plans").mock(return_value=httpx.Response(200, json={"plans": [{"id": "free"}]}))
    respx.get(f"{BASE}/api/whatever").mock(return_value=httpx.Response(200, json={"x": 1}))
    with Cork("t", base_url=BASE) as client:
        assert client.plans()["plans"][0]["id"] == "free"
        assert client.request("GET", "/api/whatever") == {"x": 1}
    respx.get(f"{BASE}/api/me").mock(return_value=httpx.Response(200, json={"uid": "legacy"}))
    with Cork("t", base_url=BASE, api_prefix="/api") as client:
        assert client.me().uid == "legacy"


STATUS = {"schema_version": 1, "status": {"indicator": "none", "description": "All systems operational"},
          "components": [{"id": "api", "status": "operational"}], "incidents": []}


@respx.mock
def test_status_reads_the_public_page_without_the_credential(sleeps, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("CORK_STATUS_URL", raising=False)
    page = respx.get("https://corkcli.com/status.json").mock(return_value=httpx.Response(200, json=STATUS))
    with Cork("tok_secret", base_url="https://api.corkcli.com") as client:
        assert client.status()["status"]["indicator"] == "none"
    assert "authorization" not in page.calls.last.request.headers, "the status page is public: no token goes to it"
    # any other server: its own record, the same shape
    own = respx.get(f"{BASE}/api/v1/status").mock(return_value=httpx.Response(200, json=STATUS))
    with Cork("t", base_url=BASE) as client:
        assert client.status()["components"][0]["id"] == "api"
    assert own.called
    # or wherever it is pointed
    monkeypatch.setenv("CORK_STATUS_URL", "https://status.example/status.json")
    other = respx.get("https://status.example/status.json").mock(return_value=httpx.Response(200, json=STATUS))
    with Cork("t", base_url=BASE) as client:
        client.status()
    assert other.called


@respx.mock
async def test_async_status(sleeps, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("CORK_STATUS_URL", raising=False)
    respx.get("https://corkcli.com/status.json").mock(return_value=httpx.Response(200, json=STATUS))
    async with AsyncCork("t", base_url="https://mcp.corkcli.com") as client:
        assert (await client.status())["schema_version"] == 1


@respx.mock
async def test_async_client_resources(aclient: AsyncCork, sleeps) -> None:
    respx.get(f"{BASE}/api/v1/activity/{ENC}").mock(side_effect=[
        httpx.Response(429, headers={"retry-after": "1"}, json={"error": "slow"}),
        httpx.Response(200, json={"repo_id": REPO, "workspaces": []}),
    ])
    save = respx.post(f"{BASE}/api/v1/memory/save").mock(return_value=httpx.Response(200, json={"ok": True, "memory_id": "n"}))
    activity = await aclient.activity.get(REPO)
    assert activity.repo_id == REPO and sleeps == [1.0]
    note = await aclient.notes.remember(REPO, "fact", tags=["a"])
    assert note.id == "n" and note.tags == ["a"]
    assert "idempotency-key" in save.calls.last.request.headers
