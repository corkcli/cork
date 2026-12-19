from __future__ import annotations

import httpx
import pytest
import respx

from cork_sdk import Cork, ConflictError

BASE = "https://api.test"


@respx.mock
def test_writes_carry_an_idempotency_key_and_reads_do_not(client: Cork) -> None:
    post = respx.post(f"{BASE}/api/v1/workspaces/ws1/messages").mock(
        return_value=httpx.Response(200, json={"ok": True, "message_id": "m1", "delivered_to": ["s1"]}))
    get = respx.get(f"{BASE}/api/v1/workspaces/ws1/messages").mock(return_value=httpx.Response(200, json={"messages": []}))
    sent = client.messages.send("github.com/acme/api", "hello", anchor="api/app.py::run")
    client.messages.list("github.com/acme/api")
    assert sent.message_id == "m1" and sent.delivered_to == ["s1"]
    key = post.calls.last.request.headers["idempotency-key"]
    assert 1 <= len(key) <= 255
    assert "idempotency-key" not in get.calls.last.request.headers


@respx.mock
def test_each_call_gets_its_own_key(client: Cork) -> None:
    route = respx.post(f"{BASE}/api/v1/memory/save").mock(return_value=httpx.Response(200, json={"ok": True, "memory_id": "n"}))
    client.notes.remember("github.com/acme/api", "one")
    client.notes.remember("github.com/acme/api", "two")
    keys = {call.request.headers["idempotency-key"] for call in route.calls}
    assert len(keys) == 2


@respx.mock
def test_retries_reuse_the_same_key(client: Cork, sleeps) -> None:
    route = respx.post(f"{BASE}/api/v1/memory/save").mock(side_effect=[
        httpx.Response(503),
        httpx.Response(409, headers={"retry-after": "1"}, json={"error": "in progress", "code": "idempotency_key_in_progress"}),
        httpx.Response(200, json={"ok": True, "memory_id": "n1"}, headers={"idempotent-replayed": "true"}),
    ])
    note = client.notes.remember("github.com/acme/api", "auth goes through middleware", anchor="api/auth.py::check")
    assert note.id == "n1" and note.fact == "auth goes through middleware" and note.anchor == "api/auth.py::check"
    keys = [call.request.headers["idempotency-key"] for call in route.calls]
    assert len(keys) == 3 and len(set(keys)) == 1
    assert sleeps[1] == 1.0


@respx.mock
def test_explicit_key_is_used(client: Cork) -> None:
    route = respx.post(f"{BASE}/api/v1/intent/defer").mock(
        return_value=httpx.Response(200, json={"ok": True, "tripwire_id": "t1", "expires": 1.5}))
    deferred = client.tasks.defer("github.com/acme/api", "finish the retry path", paths=["api/retry.py"],
                                  idempotency_key="my-key-1")
    assert deferred.id == "t1"
    assert route.calls.last.request.headers["idempotency-key"] == "my-key-1"


@respx.mock
def test_a_plain_conflict_is_not_retried(client: Cork, sleeps) -> None:
    route = respx.delete(f"{BASE}/api/v1/jobs/j1").mock(return_value=httpx.Response(409, json={"error": "already finished"}))
    with pytest.raises(ConflictError):
        client.jobs.cancel("j1")
    assert sleeps == [] and route.call_count == 1
