"""Typed payloads for the membridge Python client."""

from __future__ import annotations

from typing import Any, Literal, NotRequired, TypedDict

Visibility = Literal["local", "shared", "published"]
ExpectedAccessPolicy = Literal["private", "public"]
JobStatus = Literal["queued", "running", "polling", "blocked", "succeeded", "failed"]
JobStage = Literal[
    "queued",
    "create",
    "write",
    "finalize",
    "share",
    "publish",
    "published",
    "completed",
]


class RememberInput(TypedDict):
    namespace: str
    type: str
    title: str
    data: dict[str, Any]
    tags: NotRequired[list[str]]
    visibility: NotRequired[Visibility]


class RememberResult(TypedDict):
    id: str
    visibility: Visibility
    contentHash: str
    createdAt: str


class FindInput(TypedDict, total=False):
    namespace: str
    type: str
    tags: list[str]
    text: str
    includeSnapshots: bool
    limit: int


class MemoryItem(TypedDict):
    id: str
    namespace: str
    type: str
    title: str
    tags: list[str]
    visibility: Visibility
    contentHash: str
    createdAt: str
    updatedAt: str
    contextGraphId: str | None
    ual: str | None
    data: NotRequired[dict[str, Any]]
    source: Literal["local", "snapshot"]


class FindResult(TypedDict):
    items: list[MemoryItem]
    rulesStatus: Literal["fresh", "stale"]
    total: int


class ShareOptions(TypedDict, total=False):
    contextGraphId: str
    expectedAccessPolicy: ExpectedAccessPolicy


class PublishOptions(TypedDict, total=False):
    contextGraphId: str
    expectedAccessPolicy: ExpectedAccessPolicy
    options: dict[str, int]


class JobState(TypedDict):
    code: str
    message: str
    retryable: bool


class JobAccepted(TypedDict):
    jobId: str
    operation: Literal["share", "publish"]
    status: Literal["queued", "blocked"]
    state: JobState
    deduplicated: bool


class JobResult(TypedDict):
    jobId: str
    memoryId: str
    operation: Literal["share", "publish"]
    contextGraphId: str
    stage: JobStage
    status: JobStatus
    ual: str | None
    errorCode: str | None
    errorMessage: str | None
    retryable: bool
    attempts: int
    updatedAt: str
