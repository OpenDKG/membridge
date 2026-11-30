/** Memory tier. `published` does not imply public; the Context Graph policy decides access. */
export type Visibility = "local" | "shared" | "published";

/** Access policy expected by the caller for a share/publish pre-flight check. */
export type ExpectedAccessPolicy = "private" | "public";

export interface RememberInput {
  namespace: string;
  type: string;
  title: string;
  tags?: string[];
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
}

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

export interface JobAccepted {
  jobId: string;
  operation: "share" | "publish";
  status: "queued";
}

export type JobStage =
  | "create"
  | "write"
  | "finalize"
  | "share"
  | "publish"
  | "published"
  | "completed";

export type JobStatus = "queued" | "running" | "polling" | "succeeded" | "failed";

export interface JobResult {
  jobId: string;
  operation: "share" | "publish";
  stage: JobStage;
  status: JobStatus;
  ual: string | null;
  errorCode: string | null;
  errorMessage: string | null;
  retryable: boolean;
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
