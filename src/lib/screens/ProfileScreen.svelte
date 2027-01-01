<script lang="ts">
  import EmptyState from '../components/EmptyState.svelte';
  import { t } from '../i18n';
</script>

<EmptyState
  title={$t('profile.empty.title')}
  description={$t('profile.empty.description')}
  testId="empty-profile"
/>
