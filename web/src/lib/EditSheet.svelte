<script lang="ts">
  // Correct capture time and position of one or many photos. Saved in the library, never in the files.
  import { untrack } from 'svelte';
  import { api, org, type AssetDetail, type LocatedNeighbour, type PlaceEdit, type TimeEdit } from './api';
  import { toast } from './ui.svelte';
  import Sheet from './Sheet.svelte';
  import PlacePicker from './PlacePicker.svelte';
  import Undo from '@lucide/svelte/icons/undo-2';
  import MapPin from '@lucide/svelte/icons/map-pin';
  import MapPinOff from '@lucide/svelte/icons/map-pin-off';

  let { ids, onclose }: { ids: number[]; onclose: (saved: boolean) => void } = $props();
  const many = untrack(() => ids.length > 1);
  const n = untrack(() => ids.length).toLocaleString();

  let first = $state.raw<AssetDetail | null>(null);
  let near = $state.raw<LocatedNeighbour[]>([]);
  let failed = $state('');
  let busy = $state(false);

  // ---- time ----
  let timeMode = $state<'keep' | 'shift' | 'set' | 'reset'>(many ? 'keep' : 'set');
  let when = $state('');
  let whenWas = '';
  let sign = $state(1);
  let days = $state<number | null>(0);
  let hours = $state<number | null>(0);
  let mins = $state<number | null>(0);
  const shift = $derived(sign * ((days || 0) * 86400 + (hours || 0) * 3600 + (mins || 0) * 60));
  const taken = $derived((first?.asset.taken_at_local as string | null | undefined) ?? null);
  const pretty = (t: string) => t.replace('T', ' ');
  function moved(t: string, s: number) {
    // Plain wall-clock arithmetic, away from this browser's zone.
    return pretty(new Date(Date.parse(t + 'Z') + s * 1000).toISOString().slice(0, 19));
  }

  // ---- place ----
  type Pos = { lat: number; lon: number };
  let placeMode = $state<'keep' | 'set' | 'remove' | 'reset'>('keep');
  let pos = $state<Pos | null>(null);
  let had: Pos | null = $state.raw(null);
  let picker = $state<PlacePicker>();
  const hint = $derived(near[0] ? { lat: near[0].latitude, lon: near[0].longitude } : null);

  $effect(() => {
    const id = untrack(() => ids[0]);
    Promise.all([api.asset(id), org.locatedAround(id).catch(() => [])])
      .then(([d, around]) => {
        near = around;
        whenWas = when = (d.asset.taken_at_local as string | null) ?? '';
        const { latitude: lat, longitude: lon } = d.asset;
        if (!many && typeof lat === 'number' && typeof lon === 'number') had = pos = { lat, lon };
        first = d;
      })
      .catch((e) => (failed = String(e)));
  });
  // Choosing a position on the map or from the list is the decision to change it.
  $effect(() => {
    const p = pos;
    untrack(() => {
      if (p && (p.lat !== had?.lat || p.lon !== had?.lon)) placeMode = 'set';
      else if (placeMode === 'set') placeMode = 'keep';
    });
  });
  function setPlace(m: 'remove' | 'reset') {
    placeMode = placeMode === m ? 'keep' : m;
    pos = placeMode === 'keep' ? had : null;
  }

  const edited = $derived(first?.asset.edited as { time: boolean; location: boolean; file_taken_local: string | null; file_latitude: number | null; file_longitude: number | null } | null | undefined);
  const full = (t: string) => (t.length === 16 ? t + ':00' : t);
  const time = $derived<TimeEdit | undefined>(
    timeMode === 'reset' ? 'reset'
    : timeMode === 'shift' && shift ? { shift }
    : timeMode === 'set' && when && (many || full(when) !== whenWas) ? { set: full(when) }
    : undefined
  );
  const place = $derived<PlaceEdit | undefined>(placeMode === 'set' && pos ? { set: pos } : placeMode === 'remove' || placeMode === 'reset' ? placeMode : undefined);

  async function save() {
    if (busy || (!time && !place)) return;
    busy = true;
    try {
      const { changed } = await org.edit(ids, { time, place });
      const what = [time && '拍摄时间', place && '位置'].filter(Boolean).join('和');
      if (!changed) toast(`这些照片的${what}没有变化`);
      else toast(many ? `已修改 ${changed.toLocaleString()} 项的${what}` : `${what}已修改`);
      onclose(changed > 0);
    } catch (e) {
      toast(String(e), 'error');
      busy = false;
    }
  }
  function gap(m: number) {
    const a = Math.abs(m);
    const t = a < 1 ? '同一时刻' : a < 60 ? `${a} 分钟` : `${Math.round(a / 60)} 小时`;
    return a < 1 ? t : m < 0 ? `${t}前` : `${t}后`;
  }
</script>

<Sheet title={many ? `修改 ${n} 项的时间和位置` : '修改时间和位置'} onclose={() => !busy && onclose(false)} width={620}>
  {#if failed}
    <p class="warn">{failed}</p>
  {:else if !first}
    <p class="muted">正在读取…</p>
  {:else}
    <h4>拍摄时间</h4>
    {#if many}
      <div class="seg" role="group" aria-label="怎样修改时间">
        <button class:on={timeMode === 'keep'} onclick={() => (timeMode = 'keep')}>不改</button>
        <button class:on={timeMode === 'shift'} onclick={() => (timeMode = 'shift')}>整体前后移动</button>
        <button class:on={timeMode === 'set'} onclick={() => (timeMode = 'set')}>设为同一时间</button>
        <button class:on={timeMode === 'reset'} onclick={() => (timeMode = 'reset')}>恢复原来的</button>
      </div>
    {/if}
    {#if timeMode === 'set'}
      <div class="row">
        <input type="datetime-local" step="1" bind:value={when} aria-label="拍摄时间" />
        {#if !many && edited?.time}
          <button class="ghost" onclick={() => (timeMode = 'reset')}><Undo size={15} />恢复为 {edited.file_taken_local ? pretty(edited.file_taken_local) : '无'}</button>
        {/if}
      </div>
    {:else if timeMode === 'shift'}
      <div class="row">
        <select bind:value={sign} aria-label="方向"><option value={1}>往后</option><option value={-1}>往前</option></select>
        <label><input type="number" min="0" bind:value={days} />天</label>
        <label><input type="number" min="0" bind:value={hours} />小时</label>
        <label><input type="number" min="0" bind:value={mins} />分钟</label>
      </div>
      <p class="muted small">
        适合相机时钟不准，或出国忘了调时区。{#if taken && shift}第一张会从 {pretty(taken)} 变成 {moved(taken, shift)}。{/if}
      </p>
    {:else if timeMode === 'reset'}
      <p class="muted small">
        {many ? '改过时间的照片会恢复为文件里记录的时间。' : `会恢复为文件里的时间 ${edited?.file_taken_local ? pretty(edited.file_taken_local) : '（无）'}。`}
        {#if !many}<button class="link" onclick={() => (timeMode = 'set')}>不恢复了</button>{/if}
      </p>
    {/if}

    <h4>位置</h4>
    {#if near.length}
      <div class="near">
        <span class="muted small">{many ? '和第一张' : ''}同一段时间拍的照片在</span>
        {#each near as p (p.asset_id)}
          <button class="chip" onclick={() => picker?.go({ lat: p.latitude, lon: p.longitude })}>
            <MapPin size={13} />{(p.place && (p.place.district || p.place.city || p.place.state)) || `${p.latitude.toFixed(3)}, ${p.longitude.toFixed(3)}`}
            <span class="muted">{gap(p.minutes)}</span>
          </button>
        {/each}
      </div>
    {/if}
    <PlacePicker bind:this={picker} bind:value={pos} {hint} />
    <div class="row state">
      <span class="small" class:muted={placeMode === 'keep'}>
        {#if placeMode === 'remove'}位置会被移除，这些照片不再出现在地图上
        {:else if placeMode === 'reset'}恢复为文件里记录的位置
        {:else if pos}{pos.lat.toFixed(5)}, {pos.lon.toFixed(5)}
        {:else}{many ? '位置不改。' : '还没有位置。'}在地图上点一下就能设置{/if}
      </span>
      <span class="grow"></span>
      {#if many || edited?.location}
        <button class="ghost" class:on={placeMode === 'reset'} onclick={() => setPlace('reset')}><Undo size={15} />恢复原来的</button>
      {/if}
      {#if many || had}
        <button class="ghost" class:on={placeMode === 'remove'} onclick={() => setPlace('remove')}><MapPinOff size={15} />移除位置</button>
      {/if}
    </div>
    <p class="muted small">修改只保存在栖光的图库里，照片文件本身不会被改动，随时可以恢复。</p>
  {/if}
  {#snippet footer()}
    <button onclick={() => onclose(false)} disabled={busy}>取消</button>
    <button class="primary" onclick={save} disabled={busy || (!time && !place)}>{busy ? '正在保存…' : '保存'}</button>
  {/snippet}
</Sheet>

<style>
  h4 { font-size: 13px; color: var(--muted); margin: 18px 0 8px; font-weight: 600; }
  h4:first-child { margin-top: 4px; }
  .row { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-top: 10px; }
  h4 + .row { margin-top: 0; }
  .row label { display: inline-flex; align-items: center; gap: 6px; }
  .row input[type='number'] { width: 72px; }
  .seg { display: flex; flex-wrap: wrap; gap: 6px; }
  .seg button { font-size: 13.5px; }
  .on { border-color: var(--accent); color: var(--accent); }
  .near { display: flex; align-items: center; flex-wrap: wrap; gap: 6px; margin-bottom: 10px; }
  .state .ghost { font-size: 13px; }
  .link { background: none; border: 0; padding: 0; color: var(--accent); font-size: inherit; }
</style>
