"""cork-sdk: a typed Python client for Cork's REST API v1.

>>> from cork_sdk import Cork
>>> client = Cork()                    # CORK_TOKEN, or `cork login`'s machine credential
>>> client.activity.get("github.com/acme/api").sessions

``Collide``, ``AsyncCollide`` and ``CollideError`` are the same classes
under their names from before the rename.
"""

from ._client import AsyncCollide, AsyncCork, Collide, Cork
from ._http import RateLimit
from ._version import __version__
from .errors import (
    APIConnectionError,
    APIError,
    APITimeoutError,
    AuthenticationError,
    BadRequestError,
    CollideError,
    ConfigError,
    CorkError,
    ConflictError,
    JobFailedError,
    JobTimeoutError,
    NotFoundError,
    PermissionDeniedError,
    RateLimitError,
    ServerError,
)
from .models import (
    Activity,
    Costs,
    Deferred,
    Graph,
    GraphEdge,
    GraphNode,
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
    Session,
    WasteReport,
    Workspace,
)

__all__ = [
    "Cork",
    "AsyncCork",
    "Collide",
    "AsyncCollide",
    "RateLimit",
    "__version__",
    "CorkError",
    "CollideError",
    "ConfigError",
    "APIConnectionError",
    "APITimeoutError",
    "APIError",
    "BadRequestError",
    "AuthenticationError",
    "PermissionDeniedError",
    "NotFoundError",
    "ConflictError",
    "RateLimitError",
    "ServerError",
    "JobFailedError",
    "JobTimeoutError",
    "Activity",
    "Costs",
    "Deferred",
    "Graph",
    "GraphEdge",
    "GraphNode",
    "Job",
    "LedgerRow",
    "Me",
    "Member",
    "Message",
    "Note",
    "Recall",
    "Repo",
    "Savings",
    "SentMessage",
    "Session",
    "WasteReport",
    "Workspace",
]
