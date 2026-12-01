import type {
  FindInput,
  FindResult,
  JobAccepted,
  JobResult,
  MembridgeClient,
  MembridgeClientOptions,
  PublishOptions,
  RememberInput,
  RememberResult,
  ShareOptions,
} from "./types.js";

const REQUEST_TIMEOUT_MS = 15_000;

/** Structured failure returned by the local daemon. */
export class MembridgeApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "MembridgeApiError";
    this.status = status;
    this.code = code;
  }
}

/** The loopback daemon could not be reached or returned a non-JSON response. */
export class MembridgeTransportError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "MembridgeTransportError";
  }
}

function validateOptions(options: MembridgeClientOptions): MembridgeClientOptions {
  const baseUrl = options.baseUrl.replace(/\/+$/, "");
  if (!/^http:\/\/(127\.0\.0\.1|localhost):\d+$/.test(baseUrl)) {
    throw new TypeError("baseUrl must be a loopback HTTP URL");
  }
  if (options.token.trim().length === 0) {
    throw new TypeError("token must not be empty");
  }
  return { baseUrl, token: options.token };
}

interface ErrorBody {
  error?: {
    code?: unknown;
    message?: unknown;
  };
}

function parseApiError(status: number, text: string): MembridgeApiError {
  let body: ErrorBody | null = null;
  try {
    body = JSON.parse(text) as ErrorBody;
  } catch {
    // fall through to a generic message
  }
  const code =
    typeof body?.error?.code === "string" ? body.error.code : "HTTP_ERROR";
  const message =
    typeof body?.error?.message === "string"
      ? body.error.message
      : `daemon returned HTTP ${status}`;
  return new MembridgeApiError(status, code, message);
}

/**
 * Thin HTTP-only client for the membridge five-call contract.
 *
 * The client never opens SQLite and never reads DPAPI material. The host
 * supplies a per-session loopback token.
 */
export function createMembridgeClient(options: MembridgeClientOptions): MembridgeClient {
  const { baseUrl, token } = validateOptions(options);

  async function request<T>(path: string, body?: unknown): Promise<T> {
    const headers: Record<string, string> = {
      Accept: "application/json",
      Authorization: `Bearer ${token}`,
    };
    if (body !== undefined) {
      headers["Content-Type"] = "application/json";
    }

    const init: RequestInit = {
      method: body === undefined ? "GET" : "POST",
      headers,
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    };
    if (body !== undefined) {
      init.body = JSON.stringify(body);
    }

    let response: Response;
    try {
      response = await fetch(`${baseUrl}${path}`, init);
    } catch {
      throw new MembridgeTransportError(
        "membridged is unreachable on the configured loopback URL",
      );
    }

    const text = await response.text();
    if (!response.ok) {
      throw parseApiError(response.status, text);
    }

    try {
      return JSON.parse(text) as T;
    } catch {
      throw new MembridgeTransportError("membridged returned a non-JSON response");
    }
  }

  return {
    remember(input: RememberInput): Promise<RememberResult> {
      return request<RememberResult>("/v1/remember", input);
    },
    find(input: FindInput): Promise<FindResult> {
      return request<FindResult>("/v1/find", input);
    },
    share(memoryId: string, shareOptions: ShareOptions): Promise<JobAccepted> {
      return request<JobAccepted>("/v1/share", {
        memoryId,
        ...shareOptions,
      });
    },
    publish(memoryId: string, publishOptions: PublishOptions): Promise<JobAccepted> {
      return request<JobAccepted>("/v1/publish", {
        memoryId,
        ...publishOptions,
      });
    },
    getJob(jobId: string): Promise<JobResult> {
      return request<JobResult>(`/v1/jobs/${encodeURIComponent(jobId)}`);
    },
  };
}
