"""What can go wrong, as exceptions you can catch by kind."""

from __future__ import annotations

from typing import Any, Mapping, Optional


class CorkError(Exception):
    """Every error this package raises."""


class ConfigError(CorkError):
    """Something the client needs is missing: no token, no workspace."""


class APIConnectionError(CorkError):
    """Cork could not be reached (DNS, TLS, refused, reset)."""


class APITimeoutError(APIConnectionError):
    """Cork did not answer in time."""


class APIError(CorkError):
    """Cork answered with an error.

    ``status`` is the HTTP status, ``code`` the machine-readable error code
    when the server sends one, ``body`` the parsed response body, and
    ``request_id`` the server's request id when present (quote it to support).
    """

    def __init__(
        self,
        message: str,
        *,
        status: int,
        code: Optional[str] = None,
        body: Any = None,
        request_id: Optional[str] = None,
        headers: Optional[Mapping[str, str]] = None,
    ) -> None:
        super().__init__(message)
        self.message = message
        self.status = status
        self.code = code
        self.body = body
        self.request_id = request_id
        self.headers = dict(headers or {})

    def __str__(self) -> str:
        parts = [f"{self.status}"]
        if self.code:
            parts.append(self.code)
        text = f"[{' '.join(parts)}] {self.message}"
        if self.request_id:
            text += f" (request id {self.request_id})"
        return text


class BadRequestError(APIError):
    """400 or 422: the request was malformed or a value was invalid."""


class AuthenticationError(APIError):
    """401: no token, or the token was not accepted."""


class PermissionDeniedError(APIError):
    """403: signed in, but not allowed (another workspace, a viewer seat, a plan limit)."""


class NotFoundError(APIError):
    """404: no such workspace, repo, job or route."""


class ConflictError(APIError):
    """409: the write conflicts with the current state, or an Idempotency-Key
    was reused with a different body."""


class RateLimitError(APIError):
    """429 after the retries ran out. ``retry_after`` is the server's wait, in seconds."""

    def __init__(self, message: str, *, retry_after: Optional[float] = None, **kwargs: Any) -> None:
        super().__init__(message, **kwargs)
        self.retry_after = retry_after


class ServerError(APIError):
    """5xx after the retries ran out."""


class JobFailedError(CorkError):
    """An async job finished with ``status`` failed (or cancelled)."""

    def __init__(self, message: str, *, job: Any) -> None:
        super().__init__(message)
        self.job = job


class JobTimeoutError(CorkError):
    """``jobs.wait`` gave up before the job finished; the job may still finish."""

    def __init__(self, message: str, *, job: Any) -> None:
        super().__init__(message)
        self.job = job


def for_status(status: int) -> type:
    if status in (400, 422):
        return BadRequestError
    if status == 401:
        return AuthenticationError
    if status == 403:
        return PermissionDeniedError
    if status == 404:
        return NotFoundError
    if status == 409:
        return ConflictError
    if status == 429:
        return RateLimitError
    if status >= 500:
        return ServerError
    return APIError


# the name before the rename, kept so existing ``except CollideError`` still catches
CollideError = CorkError
