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
