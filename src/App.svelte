<script lang="ts">
  import { onMount } from 'svelte';
  import TabNav from './lib/components/TabNav.svelte';
  import ActivityScreen from './lib/screens/ActivityScreen.svelte';
  import TasksScreen from './lib/screens/TasksScreen.svelte';
  import ProfileScreen from './lib/screens/ProfileScreen.svelte';
  import { t } from './lib/i18n';
  import { getAppStatus, getCacheSnapshot, IpcError } from './lib/ipc';
  import type { AppStatus, CacheReadSnapshot, TabId } from './lib/types';

  let activeTab = $state<TabId>('activity');
  let status = $state<AppStatus | null>(null);
  let statusError = $state<string | null>(null);
  let cacheSnapshot = $state<CacheReadSnapshot | null>(null);
  let cacheError = $state<string | null>(null);

  const tabs = [
    { id: 'activity' as const, labelKey: 'nav.activity' as const },
    { id: 'tasks' as const, labelKey: 'nav.tasks' as const },
    { id: 'profile' as const, labelKey: 'nav.profile' as const },
  ];

  async function loadStatus() {
    try {
      status = await getAppStatus();
      statusError = null;
    } catch (error) {
      const detail = error instanceof IpcError ? error.message : String(error);
      statusError = $t('errors.statusLoad', { detail });
    }
  }

  async function loadCacheSnapshot() {
    try {
      cacheSnapshot = await getCacheSnapshot();
      cacheError = null;
    } catch (error) {
      const detail = error instanceof IpcError ? error.message : String(error);
      cacheError = detail;
    }
  }

  onMount(() => {
    void loadStatus();
    void loadCacheSnapshot();
  });
</script>

<div class="app-shell">
  <header class="app-header">
    <div class="brand">
      <span class="brand-mark" aria-hidden="true">◆</span>
      <h1>{$t('app.title')}</h1>
    </div>
    <p class="status-pill" role="status" aria-live="polite" aria-label={$t('status.panel.label')}>
      {#if statusError}
        {$t('app.status.error')}
      {:else if status?.shuttingDown}
        {$t('app.status.shuttingDown')}
      {:else if status}
        {$t('app.status.ready', { version: status.backendVersion })}
      {:else}
        {$t('app.status.loading')}
      {/if}
    </p>
  </header>

  {#if statusError}
    <p class="banner-error" role="alert">{statusError}</p>
  {/if}

  <TabNav {tabs} {activeTab} onSelect={(tab) => (activeTab = tab)} />

  <main class="app-main">
    <div
      id={`panel-${activeTab}`}
      class="tab-panel"
      role="tabpanel"
      aria-labelledby={`tab-${activeTab}`}
      tabindex="0"
    >
      {#if activeTab === 'activity'}
        <ActivityScreen />
      {:else if activeTab === 'tasks'}
        <TasksScreen />
      {:else}
        <ProfileScreen />
      {/if}
    </div>
  </main>

  <footer class="app-footer">
    <span>{$t('footer.version', { version: status?.backendVersion ?? '0.1.0' })}</span>
    {#if cacheSnapshot?.account}
      <span data-testid="cache-summary">
        {$t('footer.cache', {
          account: cacheSnapshot.account.username,
          repos: cacheSnapshot.repositories.length,
          issues: cacheSnapshot.issues.length,
        })}
      </span>
    {:else if cacheError}
      <span data-testid="cache-summary-unavailable">{$t('footer.cacheUnavailable')}</span>
    {/if}
  </footer>
</div>
