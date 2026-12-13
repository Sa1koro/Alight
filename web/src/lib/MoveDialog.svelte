<script lang="ts">
  // Pick a destination folder for a move; the server answers with a plan that OpDialog confirms.
  import { api, ops, type OpView, type Root } from './api';
  import Sheet from './Sheet.svelte';

  let { ids, onclose, onplan }: { ids: number[]; onclose: () => void; onplan: (p: OpView) => void } = $props();

  let dest = $state('');
  let note = $state('');
  let roots = $state<Root[]>([]);
  let busy = $state(false);
  let error = $state('');

  $effect(() => {
    api
      .roots()
      .then((r) => {
        roots = r;
        if (!dest && r.length) dest = r[0].path;
      })
      .catch(() => {});
  });

  async function plan() {
    busy = true;
    error = '';
    try {
      onplan(await ops.planMove(ids, dest.trim(), note.trim() || undefined));
    } catch (e) {
      error = String(e);
    }
    busy = false;
  }
</script>

<Sheet title="移动 {ids.length.toLocaleString()} 项到文件夹" {onclose}>
  <p class="muted small">
    目标可以是任意素材文件夹里的位置，也可以在另一块硬盘上（会先复制并校验，成功后原件移进原盘的隔离区）。Live Photo、RAW+JPG、XMP 等配套文件会一起移动；同名不会覆盖，会自动加 (1)、(2)。下一步会先列出完整计划，确认后才会动硬盘，之后也能在「操作记录」里撤销。
  </p>
  <label>
    <span>目标文件夹</span>
    <input bind:value={dest} list="alight-roots" placeholder="例如 E:\照片\2023 旅行" />
  </label>
  <datalist id="alight-roots">{#each roots as r (r.id)}<option value={r.path}></option>{/each}</datalist>
  <div class="roots">
    {#each roots as r (r.id)}
      <button class="chip" class:on={dest === r.path} onclick={() => (dest = r.path)}>{r.path}</button>
    {/each}
  </div>
  <label>
    <span>备注（可选）</span>
    <input bind:value={note} placeholder="例如 整理 2023 年旅行照片" />
  </label>
  {#if error}<p class="bad">{error}</p>{/if}
  {#snippet footer()}
    <button onclick={onclose}>取消</button>
    <button class="primary" disabled={busy || !dest.trim()} onclick={plan}>{busy ? '正在生成计划…' : '生成计划'}</button>
  {/snippet}
</Sheet>

<style>
  label { display: flex; flex-direction: column; gap: 6px; margin: 14px 0 0; font-size: 13px; color: var(--muted); }
  label input { color: var(--text); font-size: 14px; }
  .roots { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }
  .roots .chip { font-size: 12px; max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
</style>
