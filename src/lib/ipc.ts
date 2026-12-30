import { invoke } from '@tauri-apps/api/core';
import type {
  AppStatus,
  CacheReadSnapshot,
  CommandErrorPayload,
  ConnectionState,
} from './types';

export class IpcError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'IpcError';
    this.code = code;
  }
}

function isCommandErrorPayload(value: unknown): value is CommandErrorPayload {
  if (typeof value !== 'object' || value === null) {
    return false;
  }
  const candidate = value as Partial<CommandErrorPayload>;
  return typeof candidate.code === 'string' && typeof candidate.message === 'string';
}

export function toIpcError(error: unknown): IpcError {
  if (error instanceof IpcError) {
    return error;
  }
  if (isCommandErrorPayload(error)) {
    return new IpcError(error.code, error.message);
  }
  if (error instanceof Error) {
    return new IpcError('unknown', error.message);
  }
  if (typeof error === 'string') {
    return new IpcError('unknown', error);
  }
  return new IpcError('unknown', 'Unexpected IPC error');
}

async function invokeCommand<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw toIpcError(error);
  }
}

export function getAppStatus(): Promise<AppStatus> {
  return invokeCommand<AppStatus>('get_app_status');
}

export function connectGitHub(): Promise<ConnectionState> {
  return invokeCommand<ConnectionState>('connect_github');
}

export function getCacheSnapshot(): Promise<CacheReadSnapshot> {
  return invokeCommand<CacheReadSnapshot>('get_cache_snapshot');
}
