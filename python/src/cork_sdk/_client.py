"""``Cork`` (sync) and ``AsyncCork`` (async): the same resources, the
same arguments, the same models."""

from __future__ import annotations

from typing import Any, Dict, Iterable, List, Optional, TypeVar, Union

import httpx

from . import _http
from . import _specs as specs
from . import errors
from ._config import DEFAULT_API_PREFIX, base_url_from_env, env, resolve_auth
from ._http import Core, RateLimit, RetryPolicy, Spec, async_send, decode, sync_send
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

T = TypeVar("T")

# the status page is public: asked for without the credential
_STATUS_HEADERS = {"accept": "application/json", "user-agent": _http.USER_AGENT}

DEFAULT_TIMEOUT = 30.0
JOB_TIMEOUT = 600.0


def _poll_wait(job: Job, attempt: int, poll_interval: Optional[float]) -> float:
    if poll_interval is not None:
        return poll_interval
    if job.poll_after_s is not None:
        return max(0.2, min(job.poll_after_s, 30.0))
    return min(5.0, 0.5 * (1.5**attempt))


def _job_failure(job: Job) -> errors.JobFailedError:
    message = (job.error or {}).get("message") or f"job {job.id} {job.status}"
    return errors.JobFailedError(str(message), job=job)


def _messages(result: Any) -> List[Message]:
    items = result.get("messages") if isinstance(result, dict) else result
    return [Message.from_dict(m) for m in items or [] if isinstance(m, dict)] if isinstance(items, list) else []


class _Base:
    def __init__(
        self,
        token: Optional[str],
        base_url: Optional[str],
        workspace: Optional[str],
        api_prefix: Optional[str],
        max_retries: int,
        default_headers: Optional[Dict[str, str]],
    ) -> None:
        base = (base_url or base_url_from_env()).rstrip("/")
        self.workspace: Optional[str] = workspace or env("WORKSPACE") or None
        resolved = resolve_auth(token, base, self.workspace)
        if not resolved:
            raise errors.ConfigError(
                "no Cork token: pass token=, set CORK_TOKEN, or run `cork login` "
                "(which saves ~/.cork/credentials.json)"
            )
        prefix = api_prefix if api_prefix is not None else env("API_PREFIX", DEFAULT_API_PREFIX)
        self._core = Core(base_url=base, token=resolved, api_prefix=prefix.rstrip("/"),
                          retry=RetryPolicy(max_retries=max_retries), default_headers=dict(default_headers or {}))

    @property
    def base_url(self) -> str:
        return self._core.base_url

    @property
    def rate_limit(self) -> Optional[RateLimit]:
        """The RateLimit-* headers of the most recent response."""
        return self._core.rate_limit

    def __repr__(self) -> str:
        # never the token
        return f"{type(self).__name__}(base_url={self._core.base_url!r}, workspace={self.workspace!r})"


# ====================================================================== sync


class Cork(_Base):
    """A client for Cork's REST API v1.

    >>> from cork_sdk import Cork
    >>> with Cork() as client:        # CORK_TOKEN, or `cork login`'s credential
    ...     for repo in client.repos.list():
    ...         print(repo.id)
    """

    def __init__(
        self,
        token: Optional[str] = None,
        *,
        base_url: Optional[str] = None,
        workspace: Optional[str] = None,
        timeout: float = DEFAULT_TIMEOUT,
        max_retries: int = 3,
        api_prefix: Optional[str] = None,
        default_headers: Optional[Dict[str, str]] = None,
        http_client: Optional[httpx.Client] = None,
    ) -> None:
        super().__init__(token, base_url, workspace, api_prefix, max_retries, default_headers)
        self._http = http_client or httpx.Client(timeout=timeout, follow_redirects=True)
        self._owns_http = http_client is None
        self.workspaces = Workspaces(self)
        self.repos = Repos(self)
        self.activity = ActivityResource(self)
        self.messages = Messages(self)
        self.inbox = Inbox(self)
        self.notes = Notes(self)
        self.tasks = Tasks(self)
        self.savings = SavingsResource(self)
        self.costs = CostsResource(self)
        self.waste = Waste(self)
        self.graph = GraphResource(self)
        self.jobs = Jobs(self)

    # -- plumbing

    def _run(self, spec: Spec[T]) -> T:
        response = sync_send(self._core, self._http, self._core.prepare(spec))
        return decode(response, spec)

    def _ws(self, workspace: Optional[str]) -> str:
        if workspace:
            return workspace
        if self.workspace:
            return self.workspace
        mine = self.me().workspace
        if not mine:
            listed = self.workspaces.list()
            if len(listed) != 1:
                raise errors.ConfigError("this account has several workspaces: pass workspace= or set CORK_WORKSPACE")
            mine = listed[0].id
        self.workspace = mine
        return mine

    def request(self, method: str, path: str, *, params: Optional[Dict[str, Any]] = None, json: Any = None,
                idempotency_key: Optional[str] = None, headers: Optional[Dict[str, str]] = None) -> Any:
        """Any route, for what the typed methods do not cover. A relative
        ``path`` goes under ``/api/v1``; the parsed JSON comes back, or a
        :class:`Job` for a ``202``."""
        return self._run(Spec(method, path, lambda body: body, params=params, json=json,
                              idempotency_key=idempotency_key, headers=headers))

    def me(self) -> Me:
        """Who the token belongs to, and their default workspace."""
        return self._run(specs.me())

    def plans(self) -> Dict[str, Any]:
        """The plans and their limits (public)."""
        return self._run(specs.plans())

    def health(self) -> Dict[str, Any]:
        return self._run(specs.health())

    def status(self, url: Optional[str] = None) -> Dict[str, Any]:
        """Whether Cork is up: the status page's JSON (public; no
        credential is sent). Statuspage-shaped: ``status.indicator`` is
        ``none``, ``minor``, ``major`` or ``critical``; each of
        ``components`` has its ``status``, the ``checks`` behind it and its
        ``uptime`` since checks began; ``incidents`` lists open ones first.
        Schema: https://corkcli.com/docs/api#status"""
        target = specs.status_url(self._core.base_url, url) or self._core.url("status")
        response = self._http.get(target, headers=_STATUS_HEADERS)
        if response.status_code >= 400:
            _http.raise_for(response)
        return response.json()

    def close(self) -> None:
        if self._owns_http:
            self._http.close()

    def __enter__(self) -> "Cork":
        return self

    def __exit__(self, *exc: Any) -> None:
        self.close()


class _Res:
    def __init__(self, client: Cork) -> None:
        self._c = client


class Workspaces(_Res):
    def list(self) -> List[Workspace]:
        """The workspaces this account belongs to."""
        return self._c._run(specs.list_workspaces())

    def members(self, workspace: Optional[str] = None) -> List[Member]:
        return self._c._run(specs.list_members(self._c._ws(workspace)))


class Repos(_Res):
    def list(self, workspace: Optional[str] = None) -> List[Repo]:
        """The repos in a workspace."""
        return self._c._run(specs.list_repos(self._c._ws(workspace)))

    def clear_job(self, repo: str, what: str, workspace: Optional[str] = None) -> Job:
        """Start clearing a repo's ``"map"`` or ``"notes"`` (an async job; irreversible)."""
        return self._c.jobs.create("repo-clear", {"workspace_id": self._c._ws(workspace), "repo_id": repo, "what": what})


class ActivityResource(_Res):
    def get(self, repo: str, workspace: Optional[str] = None, since: Optional[float] = None) -> Activity:
        """Who is working in a repo right now and what they are doing."""
        return self._c._run(specs.activity(repo, self._c._ws(workspace), since))

    def ledger(self, repo: str, workspace: Optional[str] = None, limit: Optional[int] = None,
               before: Optional[int] = None) -> List[LedgerRow]:
        """The repo's event ledger, newest first, up to 100 rows a page (``before`` = a row's ``seq``)."""
        return self._c._run(specs.ledger(repo, self._c._ws(workspace), limit, before))

    def sessions(self, repo: str, workspace: Optional[str] = None, days: Optional[float] = None) -> List[Dict[str, Any]]:
        """Recent agent sessions in the repo (the journal)."""
        return self._c._run(specs.sessions(repo, self._c._ws(workspace), days))

    def search(self, repo: str, query: str, workspace: Optional[str] = None) -> Dict[str, Any]:
        """Search the repo's history."""
        return self._c._run(specs.search(repo, self._c._ws(workspace), query))


class Messages(_Res):
    def list(self, repo: str, workspace: Optional[str] = None, since: Optional[float] = None) -> List[Message]:
        """A repo's thread between people and agents, oldest first."""
        return self._c._run(specs.list_messages(self._c._ws(workspace), repo, since))

    def send(self, repo: str, text: str, *, to: Optional[str] = None, session: Optional[str] = None,
             anchor: Optional[str] = None, workspace: Optional[str] = None,
             idempotency_key: Optional[str] = None) -> SentMessage:
        """Message the agents in a repo: everyone, one person's (``to``), or
        whoever works on a piece of code (``anchor="path.py::symbol"``)."""
        return self._c._run(specs.send_message(self._c._ws(workspace), repo, text, to, session, anchor, idempotency_key))


class Inbox(_Res):
    def list(self, repo: str, session: Optional[str] = None) -> List[Message]:
        """Messages waiting for this caller's agents in a repo."""
        return self._c._run(specs.inbox(repo, session))

    def wait_job(self, repo: Optional[str] = None, *, session: Optional[str] = None, role: Optional[str] = None,
                 timeout_s: Optional[float] = None) -> Job:
        """Start waiting (up to ``timeout_s``, at most 3600) for a message, as an async job."""
        return self._c.jobs.create("inbox-wait", {"repo_id": repo, "session": session, "role": role, "timeout_s": timeout_s})

    def wait(self, repo: Optional[str] = None, *, session: Optional[str] = None, role: Optional[str] = None,
             timeout_s: float = 300.0) -> List[Message]:
        """Block until a message arrives or ``timeout_s`` passes; the messages."""
        job = self.wait_job(repo, session=session, role=role, timeout_s=timeout_s)
        return _messages(self._c.jobs.result(self._c.jobs.wait(job, timeout=timeout_s + 60.0)))


class Notes(_Res):
    def remember(self, repo: str, fact: str, *, anchor: Optional[str] = None, tags: Optional[Iterable[str]] = None,
                 supersedes: Optional[str] = None, agent: Optional[str] = None,
                 idempotency_key: Optional[str] = None) -> Note:
        """Save a durable fact for every agent in the repo, optionally
        anchored to code (``"path.py::symbol"``, ``"path.py"`` or ``"dir/"``)."""
        return self._c._run(specs.remember(repo, fact, anchor, tags, supersedes, agent, idempotency_key))

    def recall(self, repo: str, query: str = "", *, tags: Optional[Iterable[str]] = None,
               limit: Optional[int] = None) -> Recall:
        """Search the workspace's saved notes, each marked when its code moved since."""
        return self._c._run(specs.recall(repo, query, tags, limit))

    def decisions(self, repo: str, workspace: Optional[str] = None) -> List[Note]:
        """Standing team decisions agents are held to."""
        return self._c._run(specs.list_decisions(self._c._ws(workspace), repo))

    def decide(self, repo: str, fact: str, *, anchor: Optional[str] = None, workspace: Optional[str] = None,
               idempotency_key: Optional[str] = None) -> Note:
        """Record a standing decision, as yourself."""
        return self._c._run(specs.add_decision(self._c._ws(workspace), repo, fact, anchor, idempotency_key))

    def withdraw(self, repo: str, decision_id: str, workspace: Optional[str] = None) -> Dict[str, Any]:
        return self._c._run(specs.withdraw_decision(self._c._ws(workspace), repo, decision_id))


class Tasks(_Res):
    def defer(self, repo: str, note: str, *, paths: Optional[Iterable[str]] = None,
              symbols: Optional[Iterable[str]] = None, expires_days: Optional[float] = None,
              agent: Optional[str] = None, idempotency_key: Optional[str] = None) -> Deferred:
        """Leave work unfinished on purpose: the next agent on those paths or symbols is told."""
        return self._c._run(specs.defer(repo, note, paths, symbols, expires_days, agent, idempotency_key))


class SavingsResource(_Res):
    def get(self, repo: str, workspace: Optional[str] = None, days: Optional[float] = None) -> Savings:
        """Tokens agents did not spend because Cork answered first (default 7 days)."""
        return self._c._run(specs.savings(repo, self._c._ws(workspace), days))


class CostsResource(_Res):
    def get(self, repo: str, workspace: Optional[str] = None, days: Optional[float] = None) -> Costs:
        """What agents spent in a repo (default 7 days)."""
        return self._c._run(specs.costs(repo, self._c._ws(workspace), days))


class Waste(_Res):
    def get(self, workspace: Optional[str] = None, weeks: Optional[int] = None) -> WasteReport:
        """The weekly waste report for a workspace."""
        return self._c._run(specs.waste(self._c._ws(workspace), weeks))

    def report_job(self, workspace: Optional[str] = None, weeks: Optional[int] = None) -> Job:
        return self._c.jobs.create("waste-report", {"workspace_id": self._c._ws(workspace), "weeks": weeks})


class GraphResource(_Res):
    def get(self, repo: str, workspace: Optional[str] = None, limit: Optional[int] = None) -> Graph:
        """The repo's code graph (symbols, edges, communities), up to ``limit`` nodes."""
        return self._c._run(specs.graph(repo, self._c._ws(workspace), limit))

    def export(self, repo: str, workspace: Optional[str] = None, format: Optional[str] = None) -> Any:
        """The whole graph in an export format (the server's default when omitted)."""
        return self._c._run(specs.graph_export(repo, self._c._ws(workspace), format))

    def export_job(self, repo: str, format: Optional[str] = None) -> Job:
        return self._c.jobs.create("graph-export", {"repo_id": repo, "format": format})


class Jobs(_Res):
    def create(self, operation: str, params: Dict[str, Any], *, idempotency_key: Optional[str] = None) -> Job:
        """Start an async job: one of graph-export, waste-report, repo-clear, inbox-wait, land-turn."""
        return self._c._run(specs.create_job(operation, params, idempotency_key))

    def get(self, job: Union[Job, str]) -> Job:
        return self._c._run(specs.get_job(job.id if isinstance(job, Job) else job))

    def list(self) -> List[Job]:
        """This caller's jobs (kept 24 hours)."""
        return self._c._run(specs.list_jobs())

    def cancel(self, job: Union[Job, str]) -> Job:
        return self._c._run(specs.cancel_job(job.id if isinstance(job, Job) else job))

    def wait(self, job: Union[Job, str], *, timeout: float = JOB_TIMEOUT, poll_interval: Optional[float] = None,
             raise_on_failure: bool = True) -> Job:
        """Poll until the job finishes, honouring the server's Retry-After.
        Raises :class:`JobFailedError` for failed or cancelled jobs (unless
        ``raise_on_failure=False``) and :class:`JobTimeoutError` after ``timeout`` seconds."""
        current = job if isinstance(job, Job) else self.get(job)
        deadline = _http._monotonic() + timeout
        attempt = 0
        while not current.finished:
            pause = _poll_wait(current, attempt, poll_interval)
            if _http._monotonic() + pause > deadline:
                raise errors.JobTimeoutError(f"job {current.id} still {current.status} after {timeout:.0f}s", job=current)
            _http._sleep(pause)
            current = self.get(current.id)
            attempt += 1
        if current.failed and raise_on_failure:
            raise _job_failure(current)
        return current

    def result(self, job: Union[Job, str]) -> Any:
        """A finished job's result: inline when small, else fetched from its ``result_url``."""
        current = job if isinstance(job, Job) else self.get(job)
        if current.result is not None or (current.finished and not current.result_url and current.done):
            return current.result
        return self._c._run(specs.job_result(current))

    def run(self, operation: str, params: Dict[str, Any], *, timeout: float = JOB_TIMEOUT) -> Any:
        """Start a job, wait for it, and return its result."""
        return self.result(self.wait(self.create(operation, params), timeout=timeout))


# ====================================================================== async


class AsyncCork(_Base):
    """The async client: the same resources as :class:`Cork`, awaited.

    >>> async with AsyncCork() as client:
    ...     activity = await client.activity.get("github.com/acme/api")
    """

    def __init__(
        self,
        token: Optional[str] = None,
        *,
        base_url: Optional[str] = None,
        workspace: Optional[str] = None,
        timeout: float = DEFAULT_TIMEOUT,
        max_retries: int = 3,
        api_prefix: Optional[str] = None,
        default_headers: Optional[Dict[str, str]] = None,
        http_client: Optional[httpx.AsyncClient] = None,
    ) -> None:
        super().__init__(token, base_url, workspace, api_prefix, max_retries, default_headers)
        self._http = http_client or httpx.AsyncClient(timeout=timeout, follow_redirects=True)
        self._owns_http = http_client is None
        self.workspaces = AsyncWorkspaces(self)
        self.repos = AsyncRepos(self)
        self.activity = AsyncActivityResource(self)
        self.messages = AsyncMessages(self)
        self.inbox = AsyncInbox(self)
        self.notes = AsyncNotes(self)
        self.tasks = AsyncTasks(self)
        self.savings = AsyncSavingsResource(self)
        self.costs = AsyncCostsResource(self)
        self.waste = AsyncWaste(self)
        self.graph = AsyncGraphResource(self)
        self.jobs = AsyncJobs(self)

    async def _run(self, spec: Spec[T]) -> T:
        response = await async_send(self._core, self._http, self._core.prepare(spec))
        return decode(response, spec)

    async def _ws(self, workspace: Optional[str]) -> str:
        if workspace:
            return workspace
        if self.workspace:
            return self.workspace
        mine = (await self.me()).workspace
        if not mine:
            listed = await self.workspaces.list()
            if len(listed) != 1:
                raise errors.ConfigError("this account has several workspaces: pass workspace= or set CORK_WORKSPACE")
            mine = listed[0].id
        self.workspace = mine
        return mine

    async def request(self, method: str, path: str, *, params: Optional[Dict[str, Any]] = None, json: Any = None,
                      idempotency_key: Optional[str] = None, headers: Optional[Dict[str, str]] = None) -> Any:
        return await self._run(Spec(method, path, lambda body: body, params=params, json=json,
                                    idempotency_key=idempotency_key, headers=headers))

    async def me(self) -> Me:
        return await self._run(specs.me())

    async def plans(self) -> Dict[str, Any]:
        return await self._run(specs.plans())

    async def health(self) -> Dict[str, Any]:
        return await self._run(specs.health())

    async def status(self, url: Optional[str] = None) -> Dict[str, Any]:
        """Whether Cork is up (see :meth:`Cork.status`)."""
        target = specs.status_url(self._core.base_url, url) or self._core.url("status")
        response = await self._http.get(target, headers=_STATUS_HEADERS)
        if response.status_code >= 400:
            _http.raise_for(response)
        return response.json()

    async def aclose(self) -> None:
        if self._owns_http:
            await self._http.aclose()

    async def __aenter__(self) -> "AsyncCork":
        return self

    async def __aexit__(self, *exc: Any) -> None:
        await self.aclose()


class _ARes:
    def __init__(self, client: AsyncCork) -> None:
        self._c = client


class AsyncWorkspaces(_ARes):
    async def list(self) -> List[Workspace]:
        return await self._c._run(specs.list_workspaces())

    async def members(self, workspace: Optional[str] = None) -> List[Member]:
        return await self._c._run(specs.list_members(await self._c._ws(workspace)))


class AsyncRepos(_ARes):
    async def list(self, workspace: Optional[str] = None) -> List[Repo]:
        return await self._c._run(specs.list_repos(await self._c._ws(workspace)))

    async def clear_job(self, repo: str, what: str, workspace: Optional[str] = None) -> Job:
        return await self._c.jobs.create(
            "repo-clear", {"workspace_id": await self._c._ws(workspace), "repo_id": repo, "what": what})


class AsyncActivityResource(_ARes):
    async def get(self, repo: str, workspace: Optional[str] = None, since: Optional[float] = None) -> Activity:
        return await self._c._run(specs.activity(repo, await self._c._ws(workspace), since))

    async def ledger(self, repo: str, workspace: Optional[str] = None, limit: Optional[int] = None,
                     before: Optional[int] = None) -> List[LedgerRow]:
        return await self._c._run(specs.ledger(repo, await self._c._ws(workspace), limit, before))

    async def sessions(self, repo: str, workspace: Optional[str] = None,
                       days: Optional[float] = None) -> List[Dict[str, Any]]:
        return await self._c._run(specs.sessions(repo, await self._c._ws(workspace), days))

    async def search(self, repo: str, query: str, workspace: Optional[str] = None) -> Dict[str, Any]:
        return await self._c._run(specs.search(repo, await self._c._ws(workspace), query))


class AsyncMessages(_ARes):
    async def list(self, repo: str, workspace: Optional[str] = None, since: Optional[float] = None) -> List[Message]:
        return await self._c._run(specs.list_messages(await self._c._ws(workspace), repo, since))

    async def send(self, repo: str, text: str, *, to: Optional[str] = None, session: Optional[str] = None,
                   anchor: Optional[str] = None, workspace: Optional[str] = None,
                   idempotency_key: Optional[str] = None) -> SentMessage:
        return await self._c._run(
            specs.send_message(await self._c._ws(workspace), repo, text, to, session, anchor, idempotency_key))


class AsyncInbox(_ARes):
    async def list(self, repo: str, session: Optional[str] = None) -> List[Message]:
        return await self._c._run(specs.inbox(repo, session))

    async def wait_job(self, repo: Optional[str] = None, *, session: Optional[str] = None, role: Optional[str] = None,
                       timeout_s: Optional[float] = None) -> Job:
        return await self._c.jobs.create(
            "inbox-wait", {"repo_id": repo, "session": session, "role": role, "timeout_s": timeout_s})

    async def wait(self, repo: Optional[str] = None, *, session: Optional[str] = None, role: Optional[str] = None,
                   timeout_s: float = 300.0) -> List[Message]:
        job = await self.wait_job(repo, session=session, role=role, timeout_s=timeout_s)
        return _messages(await self._c.jobs.result(await self._c.jobs.wait(job, timeout=timeout_s + 60.0)))


class AsyncNotes(_ARes):
    async def remember(self, repo: str, fact: str, *, anchor: Optional[str] = None,
                       tags: Optional[Iterable[str]] = None, supersedes: Optional[str] = None,
                       agent: Optional[str] = None, idempotency_key: Optional[str] = None) -> Note:
        return await self._c._run(specs.remember(repo, fact, anchor, tags, supersedes, agent, idempotency_key))

    async def recall(self, repo: str, query: str = "", *, tags: Optional[Iterable[str]] = None,
                     limit: Optional[int] = None) -> Recall:
        return await self._c._run(specs.recall(repo, query, tags, limit))

    async def decisions(self, repo: str, workspace: Optional[str] = None) -> List[Note]:
        return await self._c._run(specs.list_decisions(await self._c._ws(workspace), repo))

    async def decide(self, repo: str, fact: str, *, anchor: Optional[str] = None, workspace: Optional[str] = None,
                     idempotency_key: Optional[str] = None) -> Note:
        return await self._c._run(specs.add_decision(await self._c._ws(workspace), repo, fact, anchor, idempotency_key))

    async def withdraw(self, repo: str, decision_id: str, workspace: Optional[str] = None) -> Dict[str, Any]:
        return await self._c._run(specs.withdraw_decision(await self._c._ws(workspace), repo, decision_id))


class AsyncTasks(_ARes):
    async def defer(self, repo: str, note: str, *, paths: Optional[Iterable[str]] = None,
                    symbols: Optional[Iterable[str]] = None, expires_days: Optional[float] = None,
                    agent: Optional[str] = None, idempotency_key: Optional[str] = None) -> Deferred:
        return await self._c._run(specs.defer(repo, note, paths, symbols, expires_days, agent, idempotency_key))


class AsyncSavingsResource(_ARes):
    async def get(self, repo: str, workspace: Optional[str] = None, days: Optional[float] = None) -> Savings:
        return await self._c._run(specs.savings(repo, await self._c._ws(workspace), days))


class AsyncCostsResource(_ARes):
    async def get(self, repo: str, workspace: Optional[str] = None, days: Optional[float] = None) -> Costs:
        return await self._c._run(specs.costs(repo, await self._c._ws(workspace), days))


class AsyncWaste(_ARes):
    async def get(self, workspace: Optional[str] = None, weeks: Optional[int] = None) -> WasteReport:
        return await self._c._run(specs.waste(await self._c._ws(workspace), weeks))

    async def report_job(self, workspace: Optional[str] = None, weeks: Optional[int] = None) -> Job:
        return await self._c.jobs.create("waste-report", {"workspace_id": await self._c._ws(workspace), "weeks": weeks})


class AsyncGraphResource(_ARes):
    async def get(self, repo: str, workspace: Optional[str] = None, limit: Optional[int] = None) -> Graph:
        return await self._c._run(specs.graph(repo, await self._c._ws(workspace), limit))

    async def export(self, repo: str, workspace: Optional[str] = None, format: Optional[str] = None) -> Any:
        return await self._c._run(specs.graph_export(repo, await self._c._ws(workspace), format))

    async def export_job(self, repo: str, format: Optional[str] = None) -> Job:
        return await self._c.jobs.create("graph-export", {"repo_id": repo, "format": format})


class AsyncJobs(_ARes):
    async def create(self, operation: str, params: Dict[str, Any], *, idempotency_key: Optional[str] = None) -> Job:
        return await self._c._run(specs.create_job(operation, params, idempotency_key))

    async def get(self, job: Union[Job, str]) -> Job:
        return await self._c._run(specs.get_job(job.id if isinstance(job, Job) else job))

    async def list(self) -> List[Job]:
        return await self._c._run(specs.list_jobs())

    async def cancel(self, job: Union[Job, str]) -> Job:
        return await self._c._run(specs.cancel_job(job.id if isinstance(job, Job) else job))

    async def wait(self, job: Union[Job, str], *, timeout: float = JOB_TIMEOUT, poll_interval: Optional[float] = None,
                   raise_on_failure: bool = True) -> Job:
        current = job if isinstance(job, Job) else await self.get(job)
        deadline = _http._monotonic() + timeout
        attempt = 0
        while not current.finished:
            pause = _poll_wait(current, attempt, poll_interval)
            if _http._monotonic() + pause > deadline:
                raise errors.JobTimeoutError(f"job {current.id} still {current.status} after {timeout:.0f}s", job=current)
            await _http._asleep(pause)
            current = await self.get(current.id)
            attempt += 1
        if current.failed and raise_on_failure:
            raise _job_failure(current)
        return current

    async def result(self, job: Union[Job, str]) -> Any:
        current = job if isinstance(job, Job) else await self.get(job)
        if current.result is not None or (current.finished and not current.result_url and current.done):
            return current.result
        return await self._c._run(specs.job_result(current))

    async def run(self, operation: str, params: Dict[str, Any], *, timeout: float = JOB_TIMEOUT) -> Any:
        return await self.result(await self.wait(await self.create(operation, params), timeout=timeout))


# the names before the rename, kept so existing code runs unchanged
Collide = Cork
AsyncCollide = AsyncCork
