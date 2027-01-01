import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import App from './App.svelte';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: invokeMock,
}));

const readyStatus = {
  backendVersion: '0.1.0',
  shuttingDown: false,
  backgroundWorkerRunning: true,
  heartbeat: 2,
};

const emptyCacheSnapshot = {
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

function mockBackend() {
  invokeMock.mockImplementation((command: string) => {
    if (command === 'get_app_status') {
      return Promise.resolve(readyStatus);
    }
    if (command === 'get_cache_snapshot') {
      return Promise.resolve(emptyCacheSnapshot);
    }
    if (command === 'connect_github') {
      return Promise.reject({
        code: 'not_implemented',
        message: 'GitHub integration is not implemented in the skeleton build',
      });
    }
    return Promise.reject(new Error(`unexpected command: ${command}`));
  });
}

describe('App shell', () => {
  beforeEach(() => {
    invokeMock.mockReset();
    mockBackend();
  });

  it('renders exactly three tabs and opens Activity by default', async () => {
    render(App);

    const tabs = screen.getAllByRole('tab');
    expect(tabs).toHaveLength(3);
    expect(tabs.map((tab) => tab.textContent?.trim())).toEqual(['Activity', 'Tasks', 'Profile']);
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');

    expect(
      screen.getByRole('heading', { name: 'Connect GitHub to see your activity' }),
    ).toBeVisible();
    expect(screen.getByTestId('empty-activity')).toHaveTextContent('No data');
    expect(screen.getByRole('button', { name: 'Connect GitHub' })).toBeEnabled();

    await waitFor(() => {
      expect(screen.getByRole('status')).toHaveTextContent('Backend ready · v0.1.0');
    });
  });

  it('does not render a custom close button in the app UI', () => {
    render(App);

    expect(screen.queryByRole('button', { name: /close|закрыть/i })).not.toBeInTheDocument();
  });

  it('switches between Tasks and Profile empty states and back', async () => {
    render(App);

    await fireEvent.click(screen.getByRole('tab', { name: 'Tasks' }));
    expect(screen.getByRole('tab', { name: 'Tasks' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('heading', { name: 'No projects yet' })).toBeVisible();
    expect(screen.getByTestId('empty-tasks')).toHaveTextContent('No data');
    expect(
      screen.queryByRole('heading', { name: 'Connect GitHub to see your activity' }),
    ).not.toBeInTheDocument();

    await fireEvent.click(screen.getByRole('tab', { name: 'Profile' }));
    expect(screen.getByRole('heading', { name: 'No profile data' })).toBeVisible();
    expect(screen.getByTestId('empty-profile')).toHaveTextContent('No data');

    await fireEvent.click(screen.getByRole('tab', { name: 'Activity' }));
    expect(
      screen.getByRole('heading', { name: 'Connect GitHub to see your activity' }),
    ).toBeVisible();
  });

  it('supports arrow-key tab navigation', async () => {
    render(App);
    const activityTab = screen.getByRole('tab', { name: 'Activity' });
    const tasksTab = screen.getByRole('tab', { name: 'Tasks' });

    activityTab.focus();
    await fireEvent.keyDown(activityTab, { key: 'ArrowRight' });

    expect(tasksTab).toHaveAttribute('aria-selected', 'true');
    expect(tasksTab).toHaveFocus();
    expect(screen.getByRole('heading', { name: 'No projects yet' })).toBeVisible();
  });

  it('shows an explicit error when Connect GitHub is not implemented yet', async () => {
    render(App);

    await fireEvent.click(screen.getByRole('button', { name: 'Connect GitHub' }));

    await waitFor(() => {
      expect(screen.getByRole('alert')).toHaveTextContent(
        'Connect GitHub is not available in this skeleton build. GitHub integration will be added in a later task.',
      );
    });
    expect(screen.getByRole('button', { name: 'Connect GitHub' })).toBeEnabled();
  });

  it('shows an explicit IPC error while keeping navigation usable', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'get_app_status') {
        return Promise.reject({ code: 'internal', message: 'state lock poisoned' });
      }
      if (command === 'get_cache_snapshot') {
        return Promise.resolve(emptyCacheSnapshot);
      }
      return Promise.reject(new Error(`unexpected command: ${command}`));
    });

    render(App);

    await waitFor(() => {
      expect(screen.getByRole('alert')).toHaveTextContent(
        'Could not read backend status: state lock poisoned',
      );
    });
    expect(screen.getByRole('status')).toHaveTextContent('Backend unavailable');

    await fireEvent.click(screen.getByRole('tab', { name: 'Profile' }));
    expect(screen.getByRole('heading', { name: 'No profile data' })).toBeVisible();
  });

  it('renders cached summary from local cache without network access', async () => {
    invokeMock.mockImplementation((command: string) => {
      if (command === 'get_app_status') {
        return Promise.resolve(readyStatus);
      }
      if (command === 'get_cache_snapshot') {
        return Promise.resolve({
          ...emptyCacheSnapshot,
          account: {
            id: 42,
            username: 'octocat',
            name: 'The Octocat',
            avatarUrl: null,
            htmlUrl: null,
            email: null,
            bio: null,
            company: null,
            location: null,
            publicRepos: 1,
            followers: 0,
            following: 0,
          },
          repositories: [{ id: 1001 }],
          issues: [{ id: 9001 }],
        });
      }
      return Promise.reject(new Error(`unexpected command: ${command}`));
    });

    render(App);

    await waitFor(() => {
      expect(screen.getByTestId('cache-summary')).toHaveTextContent(
        'Offline cache · @octocat · 1 repos · 1 issues',
      );
    });
    expect(invokeMock).toHaveBeenCalledWith('get_cache_snapshot', undefined);
    expect(invokeMock.mock.calls.map(([command]) => command)).toEqual([
      'get_app_status',
      'get_cache_snapshot',
    ]);
  });
});
