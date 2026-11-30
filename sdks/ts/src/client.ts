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

export class MembridgeNotImplementedError extends Error {
  constructor(operation: string) {
    super(
      `membridge-client ${operation} is a Phase 0 contract skeleton; ` +
        "the daemon HTTP routes freeze in Phase 5",
    );
    this.name = "MembridgeNotImplementedError";
  }
}

function validateOptions(options: MembridgeClientOptions): MembridgeClientOptions {
  if (!/^http:\/\/(127\.0\.0\.1|localhost):\d+$/.test(options.baseUrl.replace(/\/+$/, ""))) {
    throw new TypeError("baseUrl must be a loopback HTTP URL");
  }
  if (options.token.trim().length === 0) {
    throw new TypeError("token must not be empty");
  }
  return options;
}

/**
 * Create the thin client.
 *
 * Phase 0 exposes the final types and option validation only. The fetch
 * implementation lands in Phase 5 after the daemon route surface is frozen;
 * shipping invented routes now would make the published SDK a liability.
 */
export function createMembridgeClient(options: MembridgeClientOptions): MembridgeClient {
  validateOptions(options);

  return {
    remember(_input: RememberInput): Promise<RememberResult> {
      return Promise.reject(new MembridgeNotImplementedError("remember"));
    },
    find(_input: FindInput): Promise<FindResult> {
      return Promise.reject(new MembridgeNotImplementedError("find"));
    },
    share(_memoryId: string, _options: ShareOptions): Promise<JobAccepted> {
      return Promise.reject(new MembridgeNotImplementedError("share"));
    },
    publish(_memoryId: string, _options: PublishOptions): Promise<JobAccepted> {
      return Promise.reject(new MembridgeNotImplementedError("publish"));
    },
    getJob(_jobId: string): Promise<JobResult> {
      return Promise.reject(new MembridgeNotImplementedError("getJob"));
    },
  };
}
