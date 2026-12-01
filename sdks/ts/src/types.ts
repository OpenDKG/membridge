/** Memory tier. `published` does not imply public; the Context Graph policy decides access. */
export type Visibility = "local" | "shared" | "published";

/** Access policy expected by the caller for a share/publish pre-flight check. */
export type ExpectedAccessPolicy = "private" | "public";

export interface RememberInput {
  namespace: string;
  type: string;
  title: string;
  tags?: string[];
  /** Only `local` is accepted on remember; share/publish change the tier. */
  visibility?: Visibility;
  data: Record<string, unknown>;
}

export interface RememberResult {
  id: string;
  visibility: Visibility;
  contentHash: string;
  createdAt: string;
}

export interface FindInput {
  namespace?: string;
  type?: string;
  tags?: string[];
  text?: string;
  /** Baseline snapshots are not installed yet; `true` is rejected. */
  includeSnapshots?: boolean;
  limit?: number;
}

export interface MemoryItem {
  id: string;
  namespace: string;
  type: string;
  title: string;
  tags: string[];
  visibility: Visibility;
  contentHash: string;
  createdAt: string;
  updatedAt: string;
  contextGraphId: string | null;
  ual: string | null;
  data?: Record<string, unknown>;
  /** `snapshot` items are read-only verified baseline records. */
  source: "local" | "snapshot";
}

/** No baseline snapshot engine is installed yet; the daemon reports `stale`. */
export type RulesStatus = "fresh" | "stale";

export interface FindResult {
  items: MemoryItem[];
  rulesStatus: RulesStatus;
  total: number;
}

export interface ShareOptions {
  /** Bare Context Graph ID, not a full DID URI. */
  contextGraphId: string;
  expectedAccessPolicy?: ExpectedAccessPolicy;
}

export interface PublishOptions {
  /** Bare Context Graph ID, not a full DID URI. */
  contextGraphId: string;
  expectedAccessPolicy?: ExpectedAccessPolicy;
  options?: {
    publishEpochs?: number;
  };
}

/** State returned at enqueue time. `blocked` is not a success. */
export interface JobState {
  code: string;
  message: string;
  retryable: boolean;
}

export interface JobAccepted {
  jobId: string;
  operation: "share" | "publish";
  status: "queued" | "blocked";
  state: JobState;
  deduplicated: boolean;
}

export type JobStage =
  | "queued"
  | "create"
  | "write"
  | "finalize"
  | "share"
  | "publish"
  | "published"
  | "completed";

export type JobStatus =
  | "queued"
  | "running"
  | "polling"
  | "blocked"
  | "succeeded"
  | "failed";

export interface JobResult {
  jobId: string;
  memoryId: string;
  operation: "share" | "publish";
  contextGraphId: string;
  stage: JobStage;
  status: JobStatus;
  ual: string | null;
  errorCode: string | null;
  errorMessage: string | null;
  retryable: boolean;
  attempts: number;
  updatedAt: string;
}

export interface MembridgeClientOptions {
  baseUrl: string;
  token: string;
}

export interface MembridgeClient {
  remember(input: RememberInput): Promise<RememberResult>;
  find(input: FindInput): Promise<FindResult>;
  share(memoryId: string, options: ShareOptions): Promise<JobAccepted>;
  publish(memoryId: string, options: PublishOptions): Promise<JobAccepted>;
  getJob(jobId: string): Promise<JobResult>;
}
