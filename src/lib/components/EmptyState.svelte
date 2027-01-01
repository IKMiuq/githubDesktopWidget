<script lang="ts">
  import type { Snippet } from 'svelte';
  import { t } from '../i18n';

  let {
    title,
    description,
    testId,
    children,
  }: {
    title: string;
    description: string;
    testId?: string;
    children?: Snippet;
  } = $props();
</script>

<div class="empty-state" data-testid={testId}>
  <span class="no-data-badge">{$t('common.noData')}</span>
  <h2>{title}</h2>
  <p>{description}</p>
  {@render children?.()}
</div>
