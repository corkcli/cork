from __future__ import annotations

import json

import httpx
import pytest
import respx

from cork_sdk import AsyncCork, Cork, ConflictError, Job, JobFailedError, JobTimeoutError

BASE = "https://api.test"


def accepted(job_id: str = "j1") -> httpx.Response:
    return httpx.Response(202, headers={"location": f"/api/v1/jobs/{job_id}", "retry-after": "2"},
                          json={"job_id": job_id, "status": "queued", "poll_after_s": 2})


@respx.mock
def test_create_returns_a_job_from_202(client: Cork) -> None:
    route = respx.post(f"{BASE}/api/v1/jobs").mock(return_value=accepted())
    job = client.graph.export_job("github.com/acme/api", format="json")
    assert isinstance(job, Job)
    assert (job.id, job.status, job.location, job.poll_after_s) == ("j1", "queued", "/api/v1/jobs/j1", 2.0)
    body = json.loads(route.calls.last.request.content)
    assert body == {"operation": "graph-export", "params": {"repo_id": "github.com/acme/api", "format": "json"}}
    assert "idempotency-key" in route.calls.last.request.headers


@respx.mock
def test_wait_polls_honouring_retry_after(client: Cork, sleeps) -> None:
    respx.post(f"{BASE}/api/v1/jobs").mock(return_value=accepted())
    respx.get(f"{BASE}/api/v1/jobs/j1").mock(side_effect=[
        httpx.Response(200, headers={"retry-after": "3"}, json={"job_id": "j1", "status": "running", "progress": {"elapsed_s": 1.5}}),
        httpx.Response(200, json={"job_id": "j1", "operation": "waste-report", "status": "succeeded",
                                  "result_status": 200, "result": {"weeks": 4}}),
    ])
    job = client.waste.report_job(weeks=4)
    done = client.jobs.wait(job)
    assert done.done and done.result_status == 200
    assert sleeps == [2.0, 3.0]
    assert client.jobs.result(done) == {"weeks": 4}


@respx.mock
def test_result_url_is_fetched_when_not_inline(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/jobs/j2").mock(return_value=httpx.Response(
        200, json={"job_id": "j2", "status": "succeeded", "result_url": "/api/v1/jobs/j2/result"}))
    respx.get(f"{BASE}/api/v1/jobs/j2/result").mock(return_value=httpx.Response(200, json={"nodes": [1, 2, 3]}))
    assert client.jobs.result("j2") == {"nodes": [1, 2, 3]}


@respx.mock
def test_run_creates_waits_and_returns_the_result(client: Cork, sleeps) -> None:
    respx.post(f"{BASE}/api/v1/jobs").mock(return_value=accepted("j3"))
    respx.get(f"{BASE}/api/v1/jobs/j3").mock(return_value=httpx.Response(
        200, json={"job_id": "j3", "status": "succeeded", "result": {"ok": True}}))
    assert client.jobs.run("land-turn", {"repo_id": "r", "session": "s"}) == {"ok": True}


@respx.mock
def test_failed_job_raises(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/jobs/j4").mock(return_value=httpx.Response(
        200, json={"job_id": "j4", "status": "failed", "error": {"code": "boom", "message": "export failed"}}))
    with pytest.raises(JobFailedError, match="export failed") as caught:
        client.jobs.wait("j4")
    assert caught.value.job.error["code"] == "boom"
    assert client.jobs.wait("j4", raise_on_failure=False).failed


@respx.mock
def test_wait_times_out(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/jobs/j5").mock(return_value=httpx.Response(
        200, headers={"retry-after": "5"}, json={"job_id": "j5", "status": "running"}))
    with pytest.raises(JobTimeoutError) as caught:
        client.jobs.wait("j5", timeout=12)
    assert caught.value.job.status == "running"


@respx.mock
def test_cancel_and_conflict(client: Cork) -> None:
    respx.delete(f"{BASE}/api/v1/jobs/j6").mock(side_effect=[
        httpx.Response(200, json={"job_id": "j6", "status": "cancelled"}),
        httpx.Response(409, json={"error": "job already finished"}),
    ])
    assert client.jobs.cancel("j6").failed
    with pytest.raises(ConflictError):
        client.jobs.cancel("j6")


@respx.mock
def test_a_sync_route_answering_202_becomes_a_job(client: Cork) -> None:
    respx.get(f"{BASE}/api/v1/graph-export/github.com%2Facme%2Fapi").mock(return_value=accepted("j7"))
    job = client.graph.export("github.com/acme/api")
    assert isinstance(job, Job) and job.id == "j7"


@respx.mock
def test_inbox_wait_returns_messages(client: Cork, sleeps) -> None:
    respx.post(f"{BASE}/api/v1/jobs").mock(return_value=accepted("j8"))
    respx.get(f"{BASE}/api/v1/jobs/j8").mock(return_value=httpx.Response(200, json={
        "job_id": "j8", "status": "succeeded", "result": {"messages": [{"id": "m", "from": "ana", "message": "hi"}]}}))
    messages = client.inbox.wait("github.com/acme/api", session="s1", timeout_s=30)
    assert [(m.sender, m.text) for m in messages] == [("ana", "hi")]


@respx.mock
async def test_async_jobs(aclient: AsyncCork, sleeps) -> None:
    respx.post(f"{BASE}/api/v1/jobs").mock(return_value=accepted("ja"))
    respx.get(f"{BASE}/api/v1/jobs/ja").mock(side_effect=[
        httpx.Response(200, json={"job_id": "ja", "status": "running"}),
        httpx.Response(200, json={"job_id": "ja", "status": "succeeded", "result": [1]}),
    ])
    job = await aclient.waste.report_job()
    done = await aclient.jobs.wait(job)
    assert done.done and await aclient.jobs.result(done) == [1]
    assert sleeps[0] == 2.0
