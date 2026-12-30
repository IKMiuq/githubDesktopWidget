<script lang="ts">
  import { t, type TranslationKey } from '../i18n';
  import type { TabId } from '../types';

  interface TabItem {
    id: TabId;
    labelKey: TranslationKey;
  }

  let {
    tabs,
    activeTab,
    onSelect,
  }: {
    tabs: readonly TabItem[];
    activeTab: TabId;
    onSelect: (id: TabId) => void;
  } = $props();

  function focusTab(id: TabId) {
    onSelect(id);
    document.getElementById(`tab-${id}`)?.focus();
  }

  function handleKeydown(event: KeyboardEvent, index: number) {
    if (
      event.key !== 'ArrowRight' &&
      event.key !== 'ArrowLeft' &&
      event.key !== 'Home' &&
      event.key !== 'End'
    ) {
      return;
    }

    event.preventDefault();
    let nextIndex = index;

    if (event.key === 'ArrowRight') {
      nextIndex = (index + 1) % tabs.length;
    } else if (event.key === 'ArrowLeft') {
      nextIndex = (index - 1 + tabs.length) % tabs.length;
    } else if (event.key === 'Home') {
      nextIndex = 0;
    } else if (event.key === 'End') {
      nextIndex = tabs.length - 1;
    }

    focusTab(tabs[nextIndex].id);
  }
</script>

<nav class="tab-nav">
  <div class="tab-list" role="tablist" aria-label={$t('nav.label')}>
    {#each tabs as tab, index (tab.id)}
      <button
        id={`tab-${tab.id}`}
        type="button"
        role="tab"
        class={['tab-button', { active: activeTab === tab.id }]}
        aria-selected={activeTab === tab.id}
        aria-controls={`panel-${tab.id}`}
        tabindex={activeTab === tab.id ? 0 : -1}
        onclick={() => onSelect(tab.id)}
        onkeydown={(event) => handleKeydown(event, index)}
      >
        {$t(tab.labelKey)}
      </button>
    {/each}
  </div>
</nav>
