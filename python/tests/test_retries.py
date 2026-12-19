from __future__ import annotations

import email.utils
import time

import httpx
import pytest
import respx

from cork_sdk import APIConnectionError, Cork, RateLimitError, ServerError
from cork_sdk._http import RateLimit, parse_retry_after

BASE = "https://api.test"


@respx.mock
def test_429_waits_retry_after_then_succeeds(client: Cork, sleeps) -> None:
    route = respx.get(f"{BASE}/api/v1/workspaces").mock(side_effect=[
        httpx.Response(429, headers={"retry-after": "2"}, json={"error": "slow down", "code": "rate_limited"}),
        httpx.Response(200, json={"workspaces": [{"id": "ws1", "name": "Team"}]}),
    ])
    workspaces = client.workspaces.list()
    assert [w.id for w in workspaces] == ["ws1"]
    assert route.call_count == 2
    assert sleeps == [2.0]


@respx.mock
def test_429_uses_ratelimit_reset_without_retry_after(client: Cork, sleeps) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(side_effect=[
        httpx.Response(429, headers={"ratelimit": '"rest";r=0;t=3'}, json={"error": "slow down"}),
        httpx.Response(200, json={"uid": "u"}),
    ])
    assert client.me().uid == "u"
    assert sleeps == [3.0]


@respx.mock
def test_429_retries_run_out_into_rate_limit_error(client: Cork, sleeps) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(
        429, headers={"retry-after": "1"}, json={"error": "slow down", "code": "rate_limited", "retry_after_s": 1}))
    with pytest.raises(RateLimitError) as caught:
        client.me()
    assert caught.value.status == 429
    assert caught.value.code == "rate_limited"
    assert caught.value.retry_after == 1.0
    assert len(sleeps) == 3  # max_retries


@respx.mock
def test_server_cap_on_wait(sleeps) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(side_effect=[
        httpx.Response(503, headers={"retry-after": "3600"}),
        httpx.Response(200, json={}),
    ])
    with Cork("t", base_url=BASE) as client:
        client._core.retry.max_wait = 10
        client.me()
    assert sleeps == [10]


@respx.mock
def test_5xx_backs_off_then_raises(client: Cork, sleeps) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(502, text="bad gateway"))
    with pytest.raises(ServerError) as caught:
        client.me()
    assert caught.value.status == 502
    assert len(sleeps) == 3 and all(0 < s <= 8 for s in sleeps)


@respx.mock
def test_connection_errors_are_retried(client: Cork, sleeps) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(side_effect=[httpx.ConnectError("refused"), httpx.Response(200, json={"uid": "u"})])
    assert client.me().uid == "u"
    assert len(sleeps) == 1


@respx.mock
def test_connection_error_after_retries(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(side_effect=httpx.ConnectError("refused"))
    with pytest.raises(APIConnectionError):
        client.me()


@respx.mock
def test_no_retry_on_4xx(client: Cork, sleeps) -> None:
    route = respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(404, json={"error": "no"}))
    with pytest.raises(Exception):
        client.me()
    assert route.call_count == 1 and sleeps == []


@respx.mock
def test_rate_limit_headers_are_exposed(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(200, json={}, headers={
        "ratelimit-limit": "600", "ratelimit-remaining": "599", "ratelimit-reset": "0",
        "ratelimit-policy": '"rest";q=600;w=60'}))
    client.me()
    assert client.rate_limit is not None
    assert (client.rate_limit.limit, client.rate_limit.remaining, client.rate_limit.reset) == (600, 599, 0.0)
    assert client.rate_limit.policy == '"rest";q=600;w=60'


def test_ratelimit_header_spellings() -> None:
    structured = RateLimit.from_headers(httpx.Headers({"ratelimit": '"rest";r=12;t=4'}))
    assert structured is not None and (structured.remaining, structured.reset) == (12, 4.0)
    plain = RateLimit.from_headers(httpx.Headers({"ratelimit": "limit=100, remaining=0, reset=5"}))
    assert plain is not None and (plain.limit, plain.remaining, plain.reset) == (100, 0, 5.0)
    assert RateLimit.from_headers(httpx.Headers({})) is None


def test_retry_after_http_date() -> None:
    now = time.time()
    when = email.utils.formatdate(now + 30, usegmt=True)
    wait = parse_retry_after(when, now=now)
    assert wait is not None and 28 <= wait <= 31
    assert parse_retry_after("soon") is None
    assert parse_retry_after("-5") == 0.0
