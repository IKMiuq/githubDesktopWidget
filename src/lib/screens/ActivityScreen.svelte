<script lang="ts">
  import EmptyState from '../components/EmptyState.svelte';
  import { t } from '../i18n';
  import { connectGitHub, IpcError } from '../ipc';

  let pending = $state(false);
  let connectError = $state<string | null>(null);

  async function handleConnect() {
    pending = true;
    connectError = null;

    try {
      await connectGitHub();
    } catch (error) {
      if (error instanceof IpcError) {
        connectError =
          error.code === 'not_implemented'
            ? $t('activity.connectNotImplemented')
            : $t('errors.ipc', { detail: error.message });
      } else {
        connectError = $t('errors.unknown');
      }
    } finally {
      pending = false;
    }
  }
</script>

<EmptyState
  title={$t('activity.empty.title')}
  description={$t('activity.empty.description')}
  testId="empty-activity"
>
  <button type="button" class="primary-button" onclick={handleConnect} disabled={pending}>
    {pending ? $t('activity.connectPending') : $t('activity.connect')}
  </button>
  {#if connectError}
    <p class="inline-error" role="alert">{connectError}</p>
  {/if}
</EmptyState>
