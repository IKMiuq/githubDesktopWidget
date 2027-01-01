<script lang="ts">
  import EmptyState from '../components/EmptyState.svelte';
  import { t } from '../i18n';
</script>

<EmptyState
  title={$t('tasks.empty.title')}
  description={$t('tasks.empty.description')}
  testId="empty-tasks"
/>
