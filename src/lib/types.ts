export const TAB_IDS = ['activity', 'tasks', 'profile'] as const;

export type TabId = (typeof TAB_IDS)[number];

export interface AppStatus {
  backendVersion: string;
  shuttingDown: boolean;
  backgroundWorkerRunning: boolean;
  heartbeat: number;
}

export interface CommandErrorPayload {
  code: string;
  message: string;
}

export interface ConnectionState {
  connected: boolean;
  username: string | null;
}

export interface CacheAccount {
  id: number;
  username: string;
  name: string | null;
  avatarUrl: string | null;
  htmlUrl: string | null;
  email: string | null;
  bio: string | null;
  company: string | null;
  location: string | null;
  publicRepos: number;
  followers: number;
  following: number;
}

export interface CacheRepository {
  id: number;
  accountId: number;
  ownerLogin: string;
  name: string;
  fullName: string;
  description: string | null;
  htmlUrl: string;
  private: boolean;
  fork: boolean;
  archived: boolean;
  defaultBranch: string | null;
  language: string | null;
  stargazersCount: number;
  forksCount: number;
  openIssuesCount: number;
  pushedAt: string | null;
  createdAt: string | null;
  updatedAt: string | null;
}

export interface CacheProject {
  id: string;
  accountId: number;
  number: number;
  ownerLogin: string;
  ownerType: string;
  title: string;
  description: string | null;
  htmlUrl: string | null;
  state: string | null;
  closed: boolean;
  isPrivate: boolean;
  updatedAt: string | null;
}

export interface CacheProjectItem {
  projectId: string;
  itemType: string;
  itemId: string;
  repositoryId: number | null;
  number: number | null;
  status: string | null;
  priority: number | null;
  createdAt: string | null;
  updatedAt: string | null;
}

export interface CacheIssue {
  id: number;
  accountId: number;
  repositoryId: number;
  number: number;
  title: string;
  body: string | null;
  state: string;
  stateReason: string | null;
  htmlUrl: string;
  authorLogin: string | null;
  assigneesJson: string;
  labelsJson: string;
  commentsCount: number;
  isAssignedToMe: boolean;
  createdAt: string;
  updatedAt: string;
  closedAt: string | null;
}

export interface CachePullRequest {
  id: number;
  accountId: number;
  repositoryId: number;
  number: number;
  title: string;
  body: string | null;
  state: string;
  draft: boolean;
  merged: boolean;
  htmlUrl: string;
  authorLogin: string | null;
  headRef: string | null;
  baseRef: string | null;
  requestedReviewersJson: string;
  labelsJson: string;
  commentsCount: number;
  isAssignedToMe: boolean;
  isReviewRequested: boolean;
  createdAt: string;
  updatedAt: string;
  mergedAt: string | null;
  closedAt: string | null;
}

export interface CacheActivitySnapshot {
  accountId: number;
  day: string;
  contributionCount: number;
  level: number;
}

export interface CacheActivityEvent {
  id: string;
  accountId: number;
  eventType: string;
  actorLogin: string | null;
  repositoryId: number | null;
  repositoryName: string | null;
  title: string | null;
  htmlUrl: string | null;
  occurredAt: string;
  payloadJson: string | null;
}

export interface CacheSyncMetadata {
  accountId: number;
  resource: string;
  lastAttemptedAt: string | null;
  lastSucceededAt: string | null;
  cursor: string | null;
  etag: string | null;
  status: string;
  lastError: string | null;
  itemsSynced: number;
}

export interface CacheReadSnapshot {
  schemaVersion: number;
  account: CacheAccount | null;
  repositories: CacheRepository[];
  projects: CacheProject[];
  projectItems: CacheProjectItem[];
  issues: CacheIssue[];
  pullRequests: CachePullRequest[];
  activitySnapshots: CacheActivitySnapshot[];
  activityEvents: CacheActivityEvent[];
  syncMetadata: CacheSyncMetadata[];
}
