from __future__ import annotations

import httpx
import pytest
import respx

from cork_sdk import (
    APIError,
    AuthenticationError,
    BadRequestError,
    Cork,
    NotFoundError,
    PermissionDeniedError,
)

BASE = "https://api.test"


@pytest.mark.parametrize("status,cls", [
    (400, BadRequestError), (401, AuthenticationError), (403, PermissionDeniedError),
    (404, NotFoundError), (422, BadRequestError),
])
@respx.mock
def test_status_maps_to_an_exception(client: Cork, status: int, cls: type) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(
        status, json={"error": "nope, in words", "code": "some_code"}, headers={"x-request-id": "req-1"}))
    with pytest.raises(cls) as caught:
        client.me()
    err = caught.value
    assert isinstance(err, APIError)
    assert (err.status, err.code, err.message, err.request_id) == (status, "some_code", "nope, in words", "req-1")
    assert "nope, in words" in str(err) and "req-1" in str(err)


@respx.mock
def test_idempotency_key_reused_is_reported(client: Cork) -> None:
    respx.post(f"{BASE}/api/v1/memory/save").mock(return_value=httpx.Response(
        422, json={"error": "key reused with a different body", "code": "idempotency_key_reused"}))
    with pytest.raises(BadRequestError) as caught:
        client.notes.remember("r", "fact", idempotency_key="k")
    assert caught.value.code == "idempotency_key_reused"


@respx.mock
def test_soft_errors_in_a_200_raise(client: Cork) -> None:
    respx.post(f"{BASE}/api/v1/memory/recall").mock(return_value=httpx.Response(200, json={"ok": False, "reason": "missing repo_id"}))
    with pytest.raises(APIError, match="missing repo_id") as caught:
        client.notes.recall("")
    assert caught.value.status == 200


@respx.mock
def test_non_json_error_body(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/me").mock(return_value=httpx.Response(401, text="unauthorized"))
    with pytest.raises(AuthenticationError, match="unauthorized"):
        client.me()
