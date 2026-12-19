"""Every call the SDK makes, written once: the path under ``/api/v1``, the
parameters, and the model the answer becomes. The sync and async clients
both run these."""

from __future__ import annotations

from typing import Any, Dict, Iterable, List, Optional
from urllib.parse import quote, urlparse

from ._config import env
from ._http import Spec
from .models import (
    Activity,
    Costs,
    Deferred,
    Graph,
    Job,
    LedgerRow,
    Me,
    Member,
    Message,
    Note,
    Recall,
    Repo,
    Savings,
    SentMessage,
    WasteReport,
    Workspace,
)

JOB_OPERATIONS = ("graph-export", "waste-report", "repo-clear", "inbox-wait", "land-turn")


def _repo(repo: str) -> str:
    return quote(repo, safe="")


def _seg(value: str) -> str:
    return quote(value, safe="")


def _items(body: Any, key: str) -> List[Dict[str, Any]]:
    items = body.get(key) if isinstance(body, dict) else body
    return [item for item in items or [] if isinstance(item, dict)] if isinstance(items, list) else []


def _strings(values: Optional[Iterable[str]]) -> Optional[List[str]]:
    return None if values is None else [str(v) for v in values]


def _raw(body: Any) -> Any:
    return body


# ------------------------------------------------------------------ account


def me() -> Spec[Me]:
    return Spec("GET", "me", Me.from_dict)


def plans() -> Spec[Dict[str, Any]]:
    return Spec("GET", "plans", lambda body: body if isinstance(body, dict) else {"plans": body})


def health() -> Spec[Dict[str, Any]]:
    return Spec("GET", "health", lambda body: body if isinstance(body, dict) else {})


STATUS_URL = "https://corkcli.com/status.json"


def status_url(base_url: str, explicit: Optional[str] = None) -> Optional[str]:
    """Where the service says how it is doing: ``explicit``, else
    ``CORK_STATUS_URL`` (or ``COLLIDE_STATUS_URL``), else the status page's JSON for Cork's own
    servers. ``None`` for any other server: the client then asks that
    server's own ``/api/v1/status`` (the same shape)."""
    if explicit:
        return explicit
    configured = env("STATUS_URL")
    if configured:
        return configured
    host = (urlparse(base_url).hostname or "").lower()
    if host in ("corkcli.com", "collidemcp.com") or host.endswith((".corkcli.com", ".collidemcp.com")):
        return STATUS_URL
    return None


# ------------------------------------------------------------------ workspaces


def list_workspaces() -> Spec[List[Workspace]]:
    return Spec("GET", "workspaces", lambda body: [Workspace.from_dict(w) for w in _items(body, "workspaces")])


def list_members(workspace: str) -> Spec[List[Member]]:
    return Spec("GET", f"workspaces/{_seg(workspace)}/members",
                lambda body: [Member.from_dict(m) for m in _items(body, "members")])


def _repos(body: Any) -> List[Repo]:
    if not isinstance(body, dict):
        return []
    added: Dict[str, Any] = body["added"] if isinstance(body.get("added"), dict) else {}
    out: List[Repo] = []
    for item in body.get("repos") or []:
        if isinstance(item, str):
            out.append(Repo.from_dict({"id": item, **(added.get(item) or {})}))
        elif isinstance(item, dict):
            out.append(Repo.from_dict(item))
    return out


def list_repos(workspace: str) -> Spec[List[Repo]]:
    return Spec("GET", f"workspaces/{_seg(workspace)}/repos", _repos)


# ------------------------------------------------------------------ activity


def activity(repo: str, workspace: str, since: Optional[float] = None) -> Spec[Activity]:
    return Spec("GET", f"activity/{_repo(repo)}", Activity.from_dict, params={"workspace": workspace, "since": since})


def ledger(repo: str, workspace: str, limit: Optional[int] = None, before: Optional[int] = None) -> Spec[List[LedgerRow]]:
    return Spec("GET", f"ledger/{_repo(repo)}", lambda body: [LedgerRow.from_dict(r) for r in _items(body, "rows")],
                params={"workspace": workspace, "limit": limit, "before": before})


def sessions(repo: str, workspace: str, days: Optional[float] = None) -> Spec[List[Dict[str, Any]]]:
    return Spec("GET", f"journal/{_repo(repo)}", lambda body: _items(body, "sessions"),
                params={"workspace": workspace, "days": days})


def search(repo: str, workspace: str, query: str) -> Spec[Dict[str, Any]]:
    return Spec("GET", f"search/{_repo(repo)}", lambda body: body if isinstance(body, dict) else {"results": body},
                params={"workspace": workspace, "q": query})


# ------------------------------------------------------------------ messages


def list_messages(workspace: str, repo: str, since: Optional[float] = None) -> Spec[List[Message]]:
    return Spec("GET", f"workspaces/{_seg(workspace)}/messages",
                lambda body: [Message.from_dict(m) for m in _items(body, "messages")],
                params={"repo": repo, "since": since})


def send_message(
    workspace: str, repo: str, text: str, to: Optional[str] = None, session: Optional[str] = None,
    anchor: Optional[str] = None, idempotency_key: Optional[str] = None,
) -> Spec[SentMessage]:
    body: Dict[str, Any] = {"repo": repo, "text": text}
    for key, value in (("to", to), ("session", session), ("anchor", anchor)):
        if value:
            body[key] = value
    return Spec("POST", f"workspaces/{_seg(workspace)}/messages", SentMessage.from_dict, json=body,
                idempotency_key=idempotency_key)


def inbox(repo: str, session: Optional[str] = None) -> Spec[List[Message]]:
    body: Dict[str, Any] = {"repo_id": repo}
    if session:
        body["session"] = session
    return Spec("POST", "inbox", lambda body: [Message.from_dict(m) for m in _items(body, "messages")], json=body)


# ------------------------------------------------------------------ notes


def remember(
    repo: str, fact: str, anchor: Optional[str] = None, tags: Optional[Iterable[str]] = None,
    supersedes: Optional[str] = None, agent: Optional[str] = None, idempotency_key: Optional[str] = None,
) -> Spec[Note]:
    body: Dict[str, Any] = {"repo_id": repo, "fact": fact, "agent": agent or "cork-sdk-python"}
    if anchor:
        body["anchor"] = anchor
    if tags is not None:
        body["tags"] = _strings(tags)
    if supersedes:
        body["supersedes"] = supersedes

    def parse(answer: Any) -> Note:
        answer = answer if isinstance(answer, dict) else {}
        return Note.from_dict({"fact": fact, "anchor": anchor or "", "tags": body.get("tags") or [], **answer})

    return Spec("POST", "memory/save", parse, json=body, idempotency_key=idempotency_key)


def recall(repo: str, query: str = "", tags: Optional[Iterable[str]] = None, limit: Optional[int] = None) -> Spec[Recall]:
    body: Dict[str, Any] = {"repo_id": repo, "query": query}
    if tags is not None:
        body["tags"] = _strings(tags)
    if limit is not None:
        body["limit"] = limit
    return Spec("POST", "memory/recall", Recall.from_dict, json=body)


def list_decisions(workspace: str, repo: str) -> Spec[List[Note]]:
    return Spec("GET", f"workspaces/{_seg(workspace)}/decisions",
                lambda body: [Note.from_dict(d) for d in _items(body, "decisions")], params={"repo": repo})


def add_decision(workspace: str, repo: str, fact: str, anchor: Optional[str] = None,
                 idempotency_key: Optional[str] = None) -> Spec[Note]:
    body: Dict[str, Any] = {"repo": repo, "fact": fact}
    if anchor:
        body["path"] = anchor
    return Spec("POST", f"workspaces/{_seg(workspace)}/decisions",
                lambda answer: Note.from_dict({"fact": fact, "anchor": anchor or "", "kind": "decision",
                                               **(answer if isinstance(answer, dict) else {})}),
                json=body, idempotency_key=idempotency_key)


def withdraw_decision(workspace: str, repo: str, decision_id: str) -> Spec[Dict[str, Any]]:
    return Spec("DELETE", f"workspaces/{_seg(workspace)}/decisions/{_seg(decision_id)}",
                lambda body: body if isinstance(body, dict) else {}, params={"repo": repo})


def defer(
    repo: str, note: str, paths: Optional[Iterable[str]] = None, symbols: Optional[Iterable[str]] = None,
    expires_days: Optional[float] = None, agent: Optional[str] = None, idempotency_key: Optional[str] = None,
) -> Spec[Deferred]:
    body: Dict[str, Any] = {"repo_id": repo, "note": note, "paths": _strings(paths) or [],
                            "symbols": _strings(symbols) or [], "agent": agent or "cork-sdk-python"}
    if expires_days is not None:
        body["expires_days"] = expires_days
    return Spec("POST", "intent/defer", Deferred.from_dict, json=body, idempotency_key=idempotency_key)


# ------------------------------------------------------------------ money


def savings(repo: str, workspace: str, days: Optional[float] = None) -> Spec[Savings]:
    return Spec("GET", f"savings/{_repo(repo)}", Savings.from_dict, params={"workspace": workspace, "days": days})


def costs(repo: str, workspace: str, days: Optional[float] = None) -> Spec[Costs]:
    return Spec("GET", f"costs/{_repo(repo)}", Costs.from_dict, params={"workspace": workspace, "days": days})


def waste(workspace: str, weeks: Optional[int] = None) -> Spec[WasteReport]:
    return Spec("GET", f"workspaces/{_seg(workspace)}/waste", WasteReport.from_dict, params={"weeks": weeks})


# ------------------------------------------------------------------ graph


def graph(repo: str, workspace: str, limit: Optional[int] = None) -> Spec[Graph]:
    return Spec("GET", f"graph/{_repo(repo)}", Graph.from_dict, params={"workspace": workspace, "limit": limit})


def graph_export(repo: str, workspace: str, format: Optional[str] = None) -> Spec[Any]:
    return Spec("GET", f"graph-export/{_repo(repo)}", _raw, params={"workspace": workspace, "format": format})


# ------------------------------------------------------------------ jobs


def create_job(operation: str, params: Dict[str, Any], idempotency_key: Optional[str] = None) -> Spec[Job]:
    return Spec("POST", "jobs", lambda job: job if isinstance(job, Job) else Job.from_dict(job),
                json={"operation": operation, "params": {k: v for k, v in params.items() if v is not None}},
                idempotency_key=idempotency_key, allow_job=True)


def get_job(job_id: str) -> Spec[Job]:
    return Spec("GET", f"jobs/{_seg(job_id)}", Job.from_dict)


def list_jobs() -> Spec[List[Job]]:
    return Spec("GET", "jobs", lambda body: [Job.from_dict(j) for j in _items(body, "jobs")])


def cancel_job(job_id: str) -> Spec[Job]:
    return Spec("DELETE", f"jobs/{_seg(job_id)}", Job.from_dict)


def job_result(job: Job) -> Spec[Any]:
    path = job.result_url or f"jobs/{_seg(job.id)}/result"
    return Spec("GET", path, _raw)
