<script lang="ts">
  import { page } from '$app/state';
  const tabs = [
    { href: '/ai', label: '素材包' },
    { href: '/ai/profile', label: '画像与脉络' },
    { href: '/ai/settings', label: '连接与隐私' }
  ];
</script>

<nav class="tabs">
  {#each tabs as t (t.href)}
    <a href={t.href} class:on={page.url.pathname === t.href}>{t.label}</a>
  {/each}
</nav>

<style>
  .tabs { display: flex; gap: 4px; padding: 4px; background: var(--panel); border: 1px solid var(--line); border-radius: 12px;
    width: fit-content; max-width: 100%; overflow-x: auto; }
  a { padding: 6px 14px; border-radius: 8px; color: var(--muted); white-space: nowrap; }
  a:hover { color: var(--text); }
  a.on { background: var(--panel-2); color: var(--text); }
  @media (max-width: 640px) {
    .tabs { width: 100%; }
    a { flex: 1; text-align: center; padding: 8px 10px; }
  }
</style>
