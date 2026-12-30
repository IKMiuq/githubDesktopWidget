import { beforeEach, describe, expect, it, vi } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}));

import { connectGitHub, getAppStatus, getCacheSnapshot, IpcError, toIpcError } from './ipc';

describe('IPC client', () => {
  beforeEach(() => {
    invokeMock.mockReset();
  });

  it('forwards the typed command and returns the backend payload', async () => {
    const status = {
      backendVersion: '0.1.0',
      shuttingDown: false,
      backgroundWorkerRunning: true,
      heartbeat: 4,
    };
    invokeMock.mockResolvedValue(status);

    await expect(getAppStatus()).resolves.toEqual(status);
    expect(invokeMock).toHaveBeenCalledWith('get_app_status', undefined);
  });

  it('normalizes a serialized command error into IpcError', async () => {
    invokeMock.mockRejectedValue({
      code: 'not_implemented',
      message: 'GitHub integration is not implemented in the skeleton build',
    });

    const error = await connectGitHub().catch((reason: unknown) => reason);

    expect(error).toBeInstanceOf(IpcError);
    expect(error).toMatchObject({
      code: 'not_implemented',
      message: 'GitHub integration is not implemented in the skeleton build',
    });
    expect(invokeMock).toHaveBeenCalledWith('connect_github', undefined);
  });

  it('wraps unknown rejection values explicitly', () => {
    expect(toIpcError(new Error('bridge closed'))).toMatchObject({
      code: 'unknown',
      message: 'bridge closed',
    });
    expect(toIpcError('plain failure')).toMatchObject({
      code: 'unknown',
      message: 'plain failure',
    });
    expect(toIpcError({ unexpected: true })).toMatchObject({
      code: 'unknown',
      message: 'Unexpected IPC error',
    });
  });

  it('reads the local cache snapshot through the typed IPC command', async () => {
    const snapshot = {
      schemaVersion: 2,
      account: null,
      repositories: [],
      projects: [],
      projectItems: [],
      issues: [],
      pullRequests: [],
      activitySnapshots: [],
      activityEvents: [],
      syncMetadata: [],
    };
    invokeMock.mockResolvedValue(snapshot);

    await expect(getCacheSnapshot()).resolves.toEqual(snapshot);
    expect(invokeMock).toHaveBeenCalledWith('get_cache_snapshot', undefined);
  });
});
