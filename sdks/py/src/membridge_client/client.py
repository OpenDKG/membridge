"""HTTP-only client for the membridge five-call memory contract."""

from __future__ import annotations

import json
import socket
import urllib.error
import urllib.request
from typing import Any, Mapping, cast
from urllib.parse import quote, urlparse

from .types import (
    ExpectedAccessPolicy,
    FindInput,
    FindResult,
    JobAccepted,
    JobResult,
    RememberInput,
    RememberResult,
)

DEFAULT_TIMEOUT_SECONDS = 15.0


class MembridgeApiError(Exception):
    """Structured error returned by the local daemon."""

    def __init__(self, status: int, code: str, message: str) -> None:
        super().__init__(message)
        self.status = status
        self.code = code
        self.message = message


class MembridgeTransportError(Exception):
    """The loopback daemon could not be reached or returned non-JSON."""


class MembridgeClient:
    """Thin HTTP client. It never opens SQLite and never reads DPAPI material."""

    def __init__(
        self,
        base_url: str,
        token: str,
        *,
        timeout: float = DEFAULT_TIMEOUT_SECONDS,
    ) -> None:
        parsed = urlparse(base_url.rstrip("/"))
        if (
            parsed.scheme != "http"
            or parsed.hostname not in ("127.0.0.1", "localhost")
            or parsed.port is None
            or parsed.path not in ("", "/")
            or parsed.query
            or parsed.fragment
        ):
            raise ValueError("base_url must be a loopback HTTP URL with a port")
        if not token.strip():
            raise ValueError("token must not be empty")
        self._base_url = f"http://{parsed.hostname}:{parsed.port}"
        self._token = token
        self._timeout = timeout

    @property
    def base_url(self) -> str:
        return self._base_url

    def _request(
        self,
        method: str,
        path: str,
        body: Mapping[str, Any] | None = None,
    ) -> Any:
        data = None
        headers = {
            "Accept": "application/json",
            "Authorization": f"Bearer {self._token}",
        }
        if body is not None:
            data = json.dumps(body, separators=(",", ":")).encode("utf-8")
            headers["Content-Type"] = "application/json"

        request = urllib.request.Request(
            f"{self._base_url}{path}",
            data=data,
            headers=headers,
            method=method,
        )
        try:
            with urllib.request.urlopen(request, timeout=self._timeout) as response:
                raw = response.read()
        except urllib.error.HTTPError as error:
            raw = error.read()
            payload = _parse_json(raw)
            detail = payload.get("error", {}) if isinstance(payload, dict) else {}
            code = detail.get("code", "HTTP_ERROR") if isinstance(detail, dict) else "HTTP_ERROR"
            message = (
                detail.get("message", f"daemon returned HTTP {error.code}")
                if isinstance(detail, dict)
                else f"daemon returned HTTP {error.code}"
            )
            raise MembridgeApiError(error.code, str(code), str(message)) from error
        except (urllib.error.URLError, TimeoutError, ConnectionError, socket.timeout) as error:
            raise MembridgeTransportError(
                "membridged is unreachable on the configured loopback URL"
            ) from error

        payload = _parse_json(raw)
        if payload is None:
            raise MembridgeTransportError("membridged returned a non-JSON response")
        return payload

    def remember(
        self,
        payload: RememberInput | None = None,
        **kwargs: Any,
    ) -> RememberResult:
        body = _payload(payload, kwargs)
        return cast(RememberResult, self._request("POST", "/v1/remember", body))

    def find(self, payload: FindInput | None = None, **kwargs: Any) -> FindResult:
        body = {
            key: value
            for key, value in _payload(payload, kwargs).items()
            if value is not None
        }
        return cast(FindResult, self._request("POST", "/v1/find", body))

    def share(
        self,
        memory_id: str,
        context_graph_id: str,
        expected_access_policy: ExpectedAccessPolicy | None = None,
    ) -> JobAccepted:
        body: dict[str, Any] = {
            "memoryId": memory_id,
            "contextGraphId": context_graph_id,
        }
        if expected_access_policy is not None:
            body["expectedAccessPolicy"] = expected_access_policy
        return cast(JobAccepted, self._request("POST", "/v1/share", body))

    def publish(
        self,
        memory_id: str,
        context_graph_id: str,
        expected_access_policy: ExpectedAccessPolicy | None = None,
        publish_epochs: int | None = None,
    ) -> JobAccepted:
        body: dict[str, Any] = {
            "memoryId": memory_id,
            "contextGraphId": context_graph_id,
        }
        if expected_access_policy is not None:
            body["expectedAccessPolicy"] = expected_access_policy
        if publish_epochs is not None:
            body["options"] = {"publishEpochs": publish_epochs}
        return cast(JobAccepted, self._request("POST", "/v1/publish", body))

    def get_job(self, job_id: str) -> JobResult:
        return cast(
            JobResult,
            self._request("GET", f"/v1/jobs/{quote(job_id, safe='')}"),
        )


def _payload(payload: Mapping[str, Any] | None, kwargs: dict[str, Any]) -> dict[str, Any]:
    if payload is not None and kwargs:
        raise TypeError("pass either a payload mapping or keyword arguments, not both")
    if payload is not None:
        return dict(payload)
    return dict(kwargs)


def _parse_json(raw: bytes) -> Any:
    if not raw:
        return None
    try:
        return json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None
