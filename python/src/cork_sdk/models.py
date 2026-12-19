"""Typed views of Cork's resources.

Each model types the fields a caller reaches for and keeps the whole
response in ``raw``, because Cork's answers carry more than these fields
and grow over time: ``model["anything"]`` and ``model.get("anything")`` read
from ``raw``. Models never fail on a field the server added or left out.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from typing import Any, Dict, List, Mapping, Optional, Type, TypeVar

M = TypeVar("M", bound="Model")


def _s(data: Mapping[str, Any], key: str, default: str = "") -> str:
    value = data.get(key)
    return value if isinstance(value, str) else default


def _f(data: Mapping[str, Any], key: str) -> Optional[float]:
    value = data.get(key)
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else None


def _i(data: Mapping[str, Any], key: str, default: int = 0) -> int:
    value = data.get(key)
    return int(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else default


def _b(data: Mapping[str, Any], key: str) -> bool:
    return bool(data.get(key))


def _d(data: Mapping[str, Any], key: str) -> Dict[str, Any]:
    value = data.get(key)
    return dict(value) if isinstance(value, dict) else {}


def _l(data: Mapping[str, Any], key: str) -> List[Any]:
    value = data.get(key)
    return list(value) if isinstance(value, list) else []


@dataclass
class Model:
    raw: Dict[str, Any] = field(default_factory=dict, repr=False, compare=False)

    @classmethod
    def from_dict(cls: Type[M], data: Any) -> M:
        data = data if isinstance(data, dict) else {}
        return cls._build(data)

    @classmethod
    def _build(cls: Type[M], data: Dict[str, Any]) -> M:
        return cls(raw=data)

    def __getitem__(self, key: str) -> Any:
        return self.raw[key]

    def get(self, key: str, default: Any = None) -> Any:
        return self.raw.get(key, default)


# ------------------------------------------------------------------ account


@dataclass
class Me(Model):
    uid: str = ""
    email: str = ""
    name: str = ""
    username: str = ""
    workspace: str = ""

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Me":
        return cls(raw=data, uid=_s(data, "uid"), email=_s(data, "email"), name=_s(data, "name"),
                   username=_s(data, "username"), workspace=_s(data, "workspace"))


@dataclass
class Workspace(Model):
    id: str = ""
    name: str = ""
    owner: str = ""
    kind: str = ""
    created: Optional[float] = None

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Workspace":
        return cls(raw=data, id=_s(data, "id"), name=_s(data, "name"), owner=_s(data, "owner"),
                   kind=_s(data, "kind"), created=_f(data, "created"))


@dataclass
class Member(Model):
    uid: str = ""
    email: str = ""
    name: str = ""
    username: str = ""
    role: str = ""
    access: str = ""

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Member":
        return cls(raw=data, uid=_s(data, "uid"), email=_s(data, "email"), name=_s(data, "name"),
                   username=_s(data, "username"), role=_s(data, "role"), access=_s(data, "access"))


@dataclass
class Repo(Model):
    """A repo id (``github.com/acme/api``) in a workspace."""

    id: str = ""
    added_by: str = ""
    added: Optional[float] = None

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Repo":
        return cls(raw=data, id=_s(data, "id") or _s(data, "repo"), added_by=_s(data, "by") or _s(data, "added_by"),
                   added=_f(data, "ts") if "ts" in data else _f(data, "added"))


# ------------------------------------------------------------------ activity


@dataclass
class Session(Model):
    """One agent session working in a repo."""

    user: str = ""
    session: str = ""
    agent: str = ""
    model: str = ""
    branch: str = ""
    task: str = ""
    current_path: str = ""
    live: bool = False
    online: bool = False
    updated: Optional[float] = None
    tokens_total: int = 0
    workers: int = 0

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Session":
        return cls(raw=data, user=_s(data, "user"), session=_s(data, "session"), agent=_s(data, "agent"),
                   model=_s(data, "model"), branch=_s(data, "branch"), task=_s(data, "task"),
                   current_path=_s(data, "current_path"), live=_b(data, "live"), online=_b(data, "online"),
                   updated=_f(data, "updated"), tokens_total=_i(data, "tokens_total"), workers=_i(data, "workers"))


@dataclass
class Activity(Model):
    """Who is working in a repo right now and what they are doing."""

    repo_id: str = ""
    sessions: List[Session] = field(default_factory=list)
    intents: List[Dict[str, Any]] = field(default_factory=list)
    recent_events: List[Dict[str, Any]] = field(default_factory=list)

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Activity":
        sessions = data.get("sessions") if isinstance(data.get("sessions"), list) else data.get("workspaces")
        return cls(raw=data, repo_id=_s(data, "repo_id"),
                   sessions=[Session.from_dict(s) for s in sessions or [] if isinstance(s, dict)],
                   intents=_l(data, "intents"), recent_events=_l(data, "recent_events"))


@dataclass
class LedgerRow(Model):
    seq: int = 0
    ts: Optional[float] = None
    kind: str = ""
    payload: Dict[str, Any] = field(default_factory=dict)

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "LedgerRow":
        return cls(raw=data, seq=_i(data, "seq"), ts=_f(data, "ts"), kind=_s(data, "kind"), payload=_d(data, "payload"))


# ------------------------------------------------------------------ messages


@dataclass
class Message(Model):
    id: str = ""
    sender: str = ""
    to: str = ""
    text: str = ""
    anchor: str = ""
    ts: Optional[float] = None

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Message":
        return cls(raw=data, id=_s(data, "id"), sender=_s(data, "from"), to=_s(data, "to"),
                   text=_s(data, "message") or _s(data, "text"), anchor=_s(data, "anchor"), ts=_f(data, "ts"))


@dataclass
class SentMessage(Model):
    message_id: str = ""
    delivered_to: List[str] = field(default_factory=list)

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "SentMessage":
        return cls(raw=data, message_id=_s(data, "message_id") or _s(data, "id"),
                   delivered_to=[str(x) for x in _l(data, "delivered_to")])


# ------------------------------------------------------------------ notes


def anchor_text(anchor: Any) -> str:
    """An anchor as you would write it: ``path::symbol``, ``path`` or ``dir/``."""
    if isinstance(anchor, str):
        return anchor
    if not isinstance(anchor, dict):
        return ""
    path = _s(anchor, "path")
    if anchor.get("kind") == "symbol" and isinstance(anchor.get("symbol"), str):
        return f"{path}::{anchor['symbol']}"
    if anchor.get("kind") == "dir" and path and not path.endswith("/"):
        return f"{path}/"
    return path


@dataclass
class Note(Model):
    """A remembered fact, optionally anchored to code (``path.py::symbol``)."""

    id: str = ""
    fact: str = ""
    anchor: str = ""
    tags: List[str] = field(default_factory=list)
    # "decision" for a standing team decision, empty for a plain note
    kind: str = ""
    author: str = ""
    created: Optional[float] = None
    confidence: Optional[float] = None
    possibly_stale: bool = False

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Note":
        return cls(raw=data, id=_s(data, "id") or _s(data, "memory_id"), fact=_s(data, "fact") or _s(data, "text"),
                   anchor=anchor_text(data.get("anchor")), tags=[str(t) for t in _l(data, "tags")],
                   kind=_s(data, "kind"),
                   author=_s(data, "owner") or _s(data, "user") or _s(data, "author"), created=_f(data, "created") or _f(data, "ts"),
                   confidence=_f(data, "confidence"), possibly_stale=_b(data, "possibly_stale"))


@dataclass
class Recall(Model):
    notes: List[Note] = field(default_factory=list)
    total_matched: int = 0

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Recall":
        items = data.get("memories") if isinstance(data.get("memories"), list) else data.get("notes")
        return cls(raw=data, notes=[Note.from_dict(m) for m in items or [] if isinstance(m, dict)],
                   total_matched=_i(data, "total_matched", len(items or [])))


# ------------------------------------------------------------------ money


@dataclass
class Savings(Model):
    """Tokens agents did not spend because Cork answered first."""

    days: Optional[float] = None
    tokens_saved: int = 0
    est_usd: float = 0.0
    messages: int = 0
    totals: Dict[str, Any] = field(default_factory=dict)
    by_source: Dict[str, Any] = field(default_factory=dict)
    rows: List[Dict[str, Any]] = field(default_factory=list)

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Savings":
        totals = _d(data, "totals")
        return cls(raw=data, days=_f(data, "days"), tokens_saved=_i(totals, "tokens_saved"),
                   est_usd=_f(totals, "est_usd") or 0.0, messages=_i(totals, "messages"), totals=totals,
                   by_source=_d(data, "by_source"), rows=_l(data, "rows"))


@dataclass
class Costs(Model):
    """What agents spent in a repo, by day, model, person and token kind."""

    window_days: Optional[float] = None
    total_tokens: int = 0
    est_usd: float = 0.0
    turns: int = 0
    by_day: Dict[str, int] = field(default_factory=dict)
    by_model: Dict[str, int] = field(default_factory=dict)
    by_user: Dict[str, int] = field(default_factory=dict)
    by_kind: Dict[str, int] = field(default_factory=dict)

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Costs":
        return cls(raw=data, window_days=_f(data, "window_days"), total_tokens=_i(data, "total_tokens"),
                   est_usd=_f(data, "est_usd") or 0.0, turns=_i(data, "turns"), by_day=_d(data, "by_day"),
                   by_model=_d(data, "by_model"), by_user=_d(data, "by_user"), by_kind=_d(data, "by_kind"))


@dataclass
class WasteReport(Model):
    """The weekly waste report: stale writes blocked, conflicts caught, runs
    saved, and what the briefings saved, per week."""

    weeks: int = 0
    current_week: str = ""
    totals: Dict[str, Any] = field(default_factory=dict)
    series: List[Dict[str, Any]] = field(default_factory=list)
    headline: Dict[str, Any] = field(default_factory=dict)

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "WasteReport":
        return cls(raw=data, weeks=_i(data, "weeks"), current_week=_s(data, "current_week"), totals=_d(data, "totals"),
                   series=_l(data, "series"), headline=_d(data, "headline"))


# ------------------------------------------------------------------ graph


@dataclass
class GraphNode(Model):
    id: str = ""
    label: str = ""
    type: str = ""
    source_file: str = ""
    language: str = ""
    owner: str = ""

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "GraphNode":
        return cls(raw=data, id=_s(data, "id"), label=_s(data, "label"), type=_s(data, "type"),
                   source_file=_s(data, "source_file"), language=_s(data, "language"), owner=_s(data, "owner"))


@dataclass
class GraphEdge(Model):
    source: str = ""
    target: str = ""
    relation: str = ""

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "GraphEdge":
        return cls(raw=data, source=_s(data, "source"), target=_s(data, "target"), relation=_s(data, "relation"))


@dataclass
class Graph(Model):
    """The repo's code graph: symbols, the edges between them, communities."""

    nodes: List[GraphNode] = field(default_factory=list)
    edges: List[GraphEdge] = field(default_factory=list)
    communities: List[Dict[str, Any]] = field(default_factory=list)
    metadata: Dict[str, Any] = field(default_factory=dict)
    truncated: bool = False

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Graph":
        return cls(raw=data, nodes=[GraphNode.from_dict(n) for n in _l(data, "nodes")],
                   edges=[GraphEdge.from_dict(e) for e in _l(data, "edges")], communities=_l(data, "communities"),
                   metadata=_d(data, "metadata"), truncated=_b(data, "truncated"))


# ------------------------------------------------------------------ jobs


JOB_DONE = frozenset({"succeeded"})
JOB_FAILED = frozenset({"failed", "cancelled"})


@dataclass
class Job(Model):
    """A long-running request: ``POST /api/v1/jobs`` (or a sync route asked
    with ``Prefer: respond-async``) answered ``202`` with a ``Location``.
    Poll it with ``client.jobs.get`` or block with ``client.jobs.wait``.

    ``status`` is one of queued, running, succeeded, failed, cancelled.
    """

    id: str = ""
    operation: str = ""
    status: str = ""
    elapsed_s: Optional[float] = None
    result_status: Optional[int] = None
    result: Any = None
    result_url: Optional[str] = None
    error: Dict[str, Any] = field(default_factory=dict)
    created_at: Optional[float] = None
    finished_at: Optional[float] = None
    # where to poll, and how long the server asked to wait before polling
    location: str = ""
    poll_after_s: Optional[float] = None

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Job":
        progress = _d(data, "progress")
        error = data.get("error")
        if isinstance(error, str):
            error = {"message": error}
        result_status = data.get("result_status")
        return cls(raw=data, id=_s(data, "job_id") or _s(data, "id"), operation=_s(data, "operation"),
                   status=_s(data, "status", "queued"), elapsed_s=_f(progress, "elapsed_s"),
                   result_status=result_status if isinstance(result_status, int) else None,
                   result=data.get("result"),
                   result_url=data.get("result_url") if isinstance(data.get("result_url"), str) else None,
                   error=error if isinstance(error, dict) else {}, created_at=_f(data, "created_at"),
                   finished_at=_f(data, "finished_at"), location=_s(data, "location"),
                   poll_after_s=_f(data, "poll_after_s"))

    @property
    def done(self) -> bool:
        """Finished and succeeded."""
        return self.status in JOB_DONE

    @property
    def failed(self) -> bool:
        """Finished with failed or cancelled."""
        return self.status in JOB_FAILED

    @property
    def finished(self) -> bool:
        return self.done or self.failed


@dataclass
class Deferred(Model):
    """Work left unfinished, recorded so the next agent on that code picks it up."""

    id: str = ""
    expires: Optional[float] = None

    @classmethod
    def _build(cls, data: Dict[str, Any]) -> "Deferred":
        return cls(raw=data, id=_s(data, "tripwire_id") or _s(data, "id"), expires=_f(data, "expires"))
