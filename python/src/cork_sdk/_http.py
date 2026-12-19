"""The request loop shared by the sync and async clients: headers, retries
that honour ``Retry-After`` and ``RateLimit-*``, ``Idempotency-Key`` on every
write (one key per call, reused across that call's retries, so a retried
write lands once), and turning error responses into exceptions."""

from __future__ import annotations

import asyncio
import email.utils
import random
import time
import uuid
from dataclasses import dataclass, field
from typing import Any, Callable, Dict, Generic, Mapping, Optional, TypeVar, Union

import httpx

from . import errors
from .models import Job
from ._version import __version__

T = TypeVar("T")

WRITE_METHODS = frozenset({"POST", "PUT", "PATCH", "DELETE"})
RETRY_STATUSES = frozenset({408, 409, 425, 429, 500, 502, 503, 504})
USER_AGENT = f"cork-sdk-python/{__version__}"


# the clock and the pauses, by name, so tests can stand in for them
def _sleep(seconds: float) -> None:
    time.sleep(seconds)


async def _asleep(seconds: float) -> None:
    await asyncio.sleep(seconds)


def _monotonic() -> float:
    return time.monotonic()

DEFAULT_PREFIX = "/api/v1"


@dataclass
class Spec(Generic[T]):
    """One API call: what to send and how to read the answer."""

    method: str
    path: str
    parse: Callable[[Any], T]
    params: Optional[Dict[str, Any]] = None
    json: Any = None
    idempotency_key: Optional[str] = None
    headers: Optional[Dict[str, str]] = None
    # a 202 + Location answer is a job; parse() then receives the Job
    allow_job: bool = False


@dataclass
class RateLimit:
    """The server's RateLimit-* headers from the most recent response."""

    limit: Optional[int] = None
    remaining: Optional[int] = None
    reset: Optional[float] = None
    policy: Optional[str] = None

    @classmethod
    def from_headers(cls, headers: Mapping[str, str]) -> Optional["RateLimit"]:
        out = cls()
        found = False
        combined = headers.get("ratelimit")
        if combined:
            # draft-ietf-httpapi-ratelimit-headers, both spellings:
            # `"rest";r=598;t=0` (structured) and `limit=100, remaining=0, reset=5`
            aliases = {"r": "remaining", "t": "reset", "q": "limit"}
            for part in combined.replace(";", ",").split(","):
                key, _, value = part.strip().partition("=")
                key = key.strip().lower()
                found |= _set_field(out, aliases.get(key, key), value.strip())
        for key in ("limit", "remaining", "reset"):
            header = headers.get(f"ratelimit-{key}") or headers.get(f"x-ratelimit-{key}")
            if header is not None:
                found |= _set_field(out, key, header)
        policy = headers.get("ratelimit-policy")
        if policy:
            out.policy = policy
            found = True
        return out if found else None


def _set_field(target: RateLimit, key: str, value: str) -> bool:
    try:
        if key in ("limit", "remaining"):
            setattr(target, key, int(float(value)))
            return True
        if key == "reset":
            target.reset = float(value)
            return True
    except ValueError:
        pass
    return False


@dataclass
class RetryPolicy:
    max_retries: int = 3
    backoff_base: float = 0.5
    backoff_max: float = 8.0
    # never sleep longer than this for one retry, whatever the server asks
    max_wait: float = 60.0


def parse_retry_after(value: Optional[str], now: Optional[float] = None) -> Optional[float]:
    """Seconds to wait from a Retry-After header: delta-seconds or an HTTP date."""
    if not value:
        return None
    value = value.strip()
    try:
        return max(0.0, float(value))
    except ValueError:
        pass
    try:
        when = email.utils.parsedate_to_datetime(value)
    except (TypeError, ValueError):
        return None
    if when is None:
        return None
    return max(0.0, when.timestamp() - (now if now is not None else time.time()))


def server_wait(response: httpx.Response) -> Optional[float]:
    """How long the server asked us to wait: Retry-After first, then a
    RateLimit reset when nothing remains."""
    wait = parse_retry_after(response.headers.get("retry-after"))
    if wait is not None:
        return wait
    limit = RateLimit.from_headers(response.headers)
    if limit and limit.reset is not None and (limit.remaining in (0, None) or response.status_code == 429):
        return max(0.0, limit.reset)
    return None


def backoff(attempt: int, policy: RetryPolicy) -> float:
    return float(min(policy.backoff_max, policy.backoff_base * (2**attempt)) * (0.5 + random.random() / 2))


def should_retry(response: httpx.Response, method: str) -> bool:
    status = response.status_code
    if status not in RETRY_STATUSES:
        return False
    if status == 409:
        # only the "same Idempotency-Key still in flight" kind of conflict
        return method in WRITE_METHODS and _error_code(response) == "idempotency_key_in_progress"
    return True


def _error_body(response: httpx.Response) -> Any:
    try:
        return response.json()
    except ValueError:
        return response.text or None


def _error_code(response: httpx.Response) -> Optional[str]:
    body = _error_body(response)
    if isinstance(body, dict):
        error = body.get("error")
        if isinstance(error, dict):
            code = error.get("code") or error.get("type")
            return str(code) if code else None
        code = body.get("code")
        return str(code) if code else None
    return None


def _message_of(body: Any, fallback: str) -> str:
    if isinstance(body, dict):
        error = body.get("error")
        if isinstance(error, dict):
            return str(error.get("message") or error.get("detail") or fallback)
        for key in ("message", "detail", "error", "reason"):
            value = body.get(key)
            if isinstance(value, str) and value:
                return value
    if isinstance(body, str) and body.strip():
        return body.strip()[:500]
    return fallback


def raise_for(response: httpx.Response) -> None:
    body = _error_body(response)
    status = response.status_code
    cls = errors.for_status(status)
    kwargs: Dict[str, Any] = dict(
        status=status,
        code=_error_code(response),
        body=body,
        request_id=response.headers.get("x-request-id") or response.headers.get("request-id"),
        headers=response.headers,
    )
    message = _message_of(body, response.reason_phrase or f"HTTP {status}")
    if cls is errors.RateLimitError:
        raise errors.RateLimitError(message, retry_after=server_wait(response), **kwargs)
    raise cls(message, **kwargs)


def check_soft_error(response: httpx.Response, body: Any) -> None:
    """Some routes answer 200 with ``{"ok": false, "error": "..."}``."""
    if isinstance(body, dict) and body.get("ok") is False and (body.get("error") or body.get("reason")):
        raise errors.APIError(
            _message_of(body, "request refused"),
            status=response.status_code,
            code=_error_code(response),
            body=body,
            request_id=response.headers.get("x-request-id"),
            headers=response.headers,
        )


@dataclass
class Prepared:
    method: str
    url: str
    headers: Dict[str, str] = field(repr=False)  # carries the token
    params: Optional[Dict[str, Any]] = None
    json: Any = None


@dataclass
class Core:
    """What both clients share: where, who, and how patiently."""

    base_url: str
    token: str = field(repr=False)
    api_prefix: str = DEFAULT_PREFIX
    retry: RetryPolicy = field(default_factory=RetryPolicy)
    default_headers: Dict[str, str] = field(default_factory=dict)
    rate_limit: Optional[RateLimit] = None

    def url(self, path: str) -> str:
        if path.startswith(("http://", "https://")):
            return path
        if not path.startswith("/"):
            path = f"{self.api_prefix}/{path}"
        return f"{self.base_url}{path}"

    def prepare(self, spec: Spec[Any]) -> Prepared:
        method = spec.method.upper()
        headers = {"accept": "application/json", "user-agent": USER_AGENT, **self.default_headers, **(spec.headers or {})}
        if self.token:
            headers["authorization"] = f"Bearer {self.token}"
        if method in WRITE_METHODS:
            headers["idempotency-key"] = spec.idempotency_key or str(uuid.uuid4())
        params = {k: v for k, v in (spec.params or {}).items() if v is not None} or None
        return Prepared(method, self.url(spec.path), headers, params, spec.json)

    def note(self, response: httpx.Response) -> None:
        limit = RateLimit.from_headers(response.headers)
        if limit is not None:
            self.rate_limit = limit

    def wait_for(self, response: Optional[httpx.Response], attempt: int) -> float:
        wait = server_wait(response) if response is not None else None
        if wait is None:
            wait = backoff(attempt, self.retry)
        return min(wait, self.retry.max_wait)


def sync_send(core: Core, http: httpx.Client, prepared: Prepared) -> httpx.Response:
    attempt = 0
    while True:
        try:
            response = http.request(
                prepared.method, prepared.url, headers=prepared.headers, params=prepared.params, json=prepared.json
            )
        except httpx.TimeoutException as err:
            if attempt >= core.retry.max_retries:
                raise errors.APITimeoutError(f"Cork did not answer in time ({prepared.method} {prepared.url})") from err
            _sleep(core.wait_for(None, attempt))
            attempt += 1
            continue
        except httpx.TransportError as err:
            if attempt >= core.retry.max_retries:
                raise errors.APIConnectionError(f"could not reach Cork: {err}") from err
            _sleep(core.wait_for(None, attempt))
            attempt += 1
            continue
        core.note(response)
        if should_retry(response, prepared.method) and attempt < core.retry.max_retries:
            _sleep(core.wait_for(response, attempt))
            attempt += 1
            continue
        return response


async def async_send(core: Core, http: httpx.AsyncClient, prepared: Prepared) -> httpx.Response:
    attempt = 0
    while True:
        try:
            response = await http.request(
                prepared.method, prepared.url, headers=prepared.headers, params=prepared.params, json=prepared.json
            )
        except httpx.TimeoutException as err:
            if attempt >= core.retry.max_retries:
                raise errors.APITimeoutError(f"Cork did not answer in time ({prepared.method} {prepared.url})") from err
            await _asleep(core.wait_for(None, attempt))
            attempt += 1
            continue
        except httpx.TransportError as err:
            if attempt >= core.retry.max_retries:
                raise errors.APIConnectionError(f"could not reach Cork: {err}") from err
            await _asleep(core.wait_for(None, attempt))
            attempt += 1
            continue
        core.note(response)
        if should_retry(response, prepared.method) and attempt < core.retry.max_retries:
            await _asleep(core.wait_for(response, attempt))
            attempt += 1
            continue
        return response


def decode(response: httpx.Response, spec: Spec[T]) -> Union[T, Any]:
    """The parsed result, a Job for 202 + Location, or an exception."""
    if response.status_code >= 400:
        raise_for(response)
    body: Any = None
    if response.content:
        try:
            body = response.json()
        except ValueError:
            body = response.text
    if response.status_code == 202 and (response.headers.get("location") or spec.allow_job):
        job = job_from_202(response, body)
        return spec.parse(job) if spec.allow_job else job
    check_soft_error(response, body)
    result = spec.parse(body)
    if isinstance(result, Job):
        stamp_job(result, response)
    return result


def stamp_job(job: Job, response: httpx.Response) -> Job:
    """Where to poll and how long to wait first, from the response headers."""
    location = response.headers.get("location")
    if location and not job.location:
        job.location = location
    wait = parse_retry_after(response.headers.get("retry-after"))
    if wait is not None:
        job.poll_after_s = wait
    return job


def job_from_202(response: httpx.Response, body: Any) -> Job:
    job = Job.from_dict(body if isinstance(body, dict) else {})
    if not job.id:
        location = response.headers.get("location", "")
        job.id = location.rstrip("/").rsplit("/", 1)[-1] if location else ""
    return stamp_job(job, response)
