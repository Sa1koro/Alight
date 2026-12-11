<script lang="ts">
  import { onMount } from 'svelte';
  import { api, fmtBytes, thumbUrl } from '$lib/api';
  import { openViewer } from '$lib/viewer-state.svelte';

  let data = $state<any>(null);
  let offset = $state(0);
  async function load() {
    data = await api.duplicates(offset);
  }
  onMount(load);
</script>

<div class="wrap">
  <h1>重复文件</h1>
  {#if data}
    <p class="muted">
      找到 {data.total} 组内容完全相同的文件，多出来的副本共占 {fmtBytes(data.wasted_bytes)}。
      当前版本只做检查，不会删除任何文件；清理（移入隔离区、可撤销）会在下一阶段加入。
    </p>
    {#each data.groups as g (g.id)}
      <div class="group">
        {#if g.members[0]?.asset_id}
          <button class="thumb" onclick={() => openViewer(g.members[0].asset_id, [g.members[0].asset_id])}>
            <img src={thumbUrl(g.members[0].asset_id)} alt="" loading="lazy" />
          </button>
        {/if}
        <div class="members">
          <div class="muted">{fmtBytes(g.size)} × {g.members.length} 份</div>
          {#each g.members as m (m.file_id)}
            <div class="m">
              {#if m.suggested_keep}<span class="keep">建议保留</span>{:else}<span class="dup">副本</span>{/if}
              <span class="mono">{m.path}</span>
              {#if !m.online}<span class="off">离线</span>{/if}
            </div>
          {/each}
        </div>
      </div>
    {:else}
      <p>没有发现重复文件。</p>
    {/each}
    {#if data.total > 100}
      <div class="pager">
        <button disabled={offset === 0} onclick={() => { offset = Math.max(0, offset - 100); load(); }}>上一页</button>
        <span class="muted">{offset + 1} – {Math.min(offset + 100, data.total)} / {data.total}</span>
        <button disabled={offset + 100 >= data.total} onclick={() => { offset += 100; load(); }}>下一页</button>
      </div>
    {/if}
  {/if}
</div>

<style>
  .wrap { max-width: 1100px; padding: 24px 32px; }
  h1 { font-size: 22px; margin: 0 0 8px; }
  .group { display: flex; gap: 16px; padding: 12px 0; border-bottom: 1px solid var(--line); }
  .thumb { padding: 0; border: 0; width: 120px; height: 90px; flex: none; background: var(--panel-2); }
  .thumb img { width: 100%; height: 100%; object-fit: cover; }
  .members { min-width: 0; display: flex; flex-direction: column; gap: 4px; }
  .m { display: flex; gap: 8px; align-items: baseline; }
  .mono { word-break: break-all; }
  .keep, .dup { font-size: 11px; padding: 0 6px; border-radius: 3px; flex: none; }
  .keep { background: var(--good); color: #000; } .dup { background: var(--panel-2); color: var(--muted); }
  .off { color: var(--bad); font-size: 12px; }
  .pager { display: flex; gap: 12px; align-items: center; margin-top: 16px; }
</style>
