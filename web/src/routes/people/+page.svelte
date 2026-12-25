<script lang="ts">
  // Everybody found in the photos: name, merge, hide. Opening one shows their photos in the timeline.
  import { goto } from '$app/navigation';
  import { smart, faceUrl, type Person } from '$lib/api';
  import { filter } from '$lib/filter.svelte';
  import { live } from '$lib/live.svelte';
  import { toast } from '$lib/ui.svelte';
  import { loadPeople } from '$lib/people.svelte';
  import Users from '@lucide/svelte/icons/users-round';
  import Search from '@lucide/svelte/icons/search';
  import Check from '@lucide/svelte/icons/check';
  import Pencil from '@lucide/svelte/icons/pencil';

  let list = $state.raw<Person[] | null>(null);
  let on = $state(true);
  let error = $state('');
  let find = $state('');
  let hidden = $state(false);
  /** Choosing several people, to merge or hide them. */
  let choosing = $state(false);
  let chosen = $state<number[]>([]);
  let editing = $state<number | null>(null);
  let name = $state('');
  let limit = $state(120);

  async function load() {
    const h = hidden;
    try {
      const r = await smart.people(h);
      if (h !== hidden) return;
      list = r.people;
      on = r.on;
      error = '';
    } catch (e) {
      error = String(e);
    }
  }
  $effect(() => {
    live.tick;
    hidden;
    load();
  });
  function changed() {
    loadPeople(true);
    return load();
  }

  const shown = $derived.by(() => {
    const s = find.trim().toLowerCase();
    return s ? (list ?? []).filter((p) => p.name.toLowerCase().includes(s)) : (list ?? []);
  });

  function open(p: Person) {
    if (choosing) {
      chosen = chosen.includes(p.id) ? chosen.filter((x) => x !== p.id) : [...chosen, p.id];
      return;
    }
    filter.f = { person: [String(p.id)] };
    goto('/');
  }
  function edit(p: Person) {
    editing = p.id;
    name = p.name;
  }
  const focus = (el: HTMLInputElement) => el.select();
  async function rename(p: Person) {
    if (editing !== p.id) return;
    editing = null;
    const n = name.trim();
    if (n === p.name) return;
    const same = n && list?.find((x) => x.name === n && x.id !== p.id);
    try {
      if (same) {
        if (!confirm(`已经有一个“${n}”了。把这两个人合并成一个？\n\n合并后不能自动拆开。`)) return;
        await smart.merge(same.id, [p.id]);
        toast(`已合并到“${n}”`);
      } else await smart.updatePerson(p.id, { name: n });
      await changed();
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  function stop() {
    choosing = false;
    chosen = [];
  }
  async function merge() {
    const who = shown.filter((p) => chosen.includes(p.id));
    // The one with a name and the most photos stays.
    const into = who.find((p) => p.name) ?? who[0];
    if (!confirm(`把选中的 ${who.length} 个人合并成一个${into.name ? `“${into.name}”` : ''}？\n\n合并后不能自动拆开。`)) return;
    try {
      await smart.merge(into.id, who.filter((p) => p.id !== into.id).map((p) => p.id));
      toast('已合并');
      stop();
      await changed();
    } catch (e) {
      toast(String(e), 'error');
    }
  }
  async function hide() {
    try {
      for (const id of chosen) await smart.updatePerson(id, { hidden: !hidden });
      toast(hidden ? '已恢复显示' : '已隐藏，照片本身不受影响');
      stop();
      await changed();
    } catch (e) {
      toast(String(e), 'error');
    }
  }
</script>

<div class="page-pad">
  <div class="titlerow">
    <h1 class="page-title">人物</h1>
    <span class="grow"></span>
    {#if choosing}
      <span class="muted">已选 {chosen.length} 人</span>
      <button onclick={merge} disabled={chosen.length < 2}>合并成一个人</button>
      <button onclick={hide} disabled={!chosen.length}>{hidden ? '恢复显示' : '隐藏'}</button>
      <button onclick={stop}>取消</button>
    {:else}
      {#if list?.length}
        <label class="find"><Search size={15} /><input type="search" placeholder="查找名字" bind:value={find} /></label>
        <button onclick={() => (choosing = true)}>选择</button>
      {/if}
      <button onclick={() => ((hidden = !hidden), (list = null))}>{hidden ? '返回全部人物' : '已隐藏的'}</button>
    {/if}
  </div>
  {#if error}
    <p class="bad">{error} <button onclick={load}>重试</button></p>
  {:else if list && !list.length}
    <div class="none muted">
      <Users size={44} strokeWidth={1.3} />
      {#if hidden}<p>没有隐藏的人物。</p>
      {:else if !on}<p>开启人物识别后，栖光会找出照片里的人脸，把同一个人归到一起。识别在这台电脑上进行，照片不会上传。</p><a class="go" href="/settings#smart">去开启</a>
      {:else}<p>还没有认出人物。同一个人至少要出现在几张照片里，才会出现在这里。</p><a class="link" href="/settings#smart">查看识别进度</a>{/if}
    </div>
  {:else if list && !shown.length}
    <p class="muted">没有找到“{find}”。</p>
  {:else if list}
    <p class="muted small lead">点头像看这个人的照片，点名字可以改名。</p>
    <div class="grid">
      {#each shown.slice(0, limit) as p (p.id)}
        <div class="person" class:chosen={chosen.includes(p.id)}>
          <button class="pic" onclick={() => open(p)} aria-pressed={choosing ? chosen.includes(p.id) : undefined} aria-label={p.name || '未命名的人'}>
            {#if p.face}<img src={faceUrl(p.face)} alt="" loading="lazy" />{/if}
            {#if chosen.includes(p.id)}<span class="tick"><Check size={18} /></span>{/if}
          </button>
          {#if editing === p.id}
            <input class="edit" bind:value={name} use:focus placeholder="名字" enterkeyhint="done" onblur={() => rename(p)}
              onkeydown={(e) => (e.key === 'Enter' ? e.currentTarget.blur() : e.key === 'Escape' && (editing = null))} />
          {:else}
            <button class="name" class:muted={!p.name} onclick={() => edit(p)} disabled={choosing} title="改名">{p.name || '添加名字'}<Pencil size={11} /></button>
          {/if}
          <span class="muted small tnum">{p.count.toLocaleString()} 项</span>
        </div>
      {/each}
    </div>
    {#if shown.length > limit}<button class="moreb" onclick={() => (limit += 240)}>显示更多（还有 {(shown.length - limit).toLocaleString()} 人）</button>{/if}
  {/if}
</div>

<style>
  .titlerow { display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 6px; }
  .lead { margin: 0 0 18px; }
  .find { display: flex; align-items: center; gap: 6px; height: 36px; padding: 0 12px; background: var(--panel); border: 1px solid var(--line); border-radius: 10px; color: var(--muted); }
  .find input { border: 0; background: transparent; padding: 0; width: 130px; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(124px, 1fr)); gap: 22px 14px; }
  :global(.compact) .grid { grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 18px 8px; }
  .person { display: flex; flex-direction: column; align-items: center; gap: 3px; min-width: 0; }
  .pic { position: relative; width: 104px; height: 104px; max-width: 100%; padding: 0; border-radius: 50%; overflow: hidden; border: 0; background: var(--panel-2); margin-bottom: 4px; }
  .pic img { width: 100%; height: 100%; object-fit: cover; display: block; transition: transform .3s var(--ease); }
  .pic:hover img { transform: scale(1.05); }
  .chosen .pic { box-shadow: 0 0 0 3px var(--accent); }
  .tick { position: absolute; inset: 0; display: grid; place-items: center; background: rgba(0, 0, 0, .4); color: #fff; }
  .name { position: relative; max-width: 100%; border: 0; background: none; padding: 2px 6px; font-weight: 600; }
  .name:disabled { opacity: 1; }
  .name.muted { font-weight: 400; }
  .name :global(svg) { position: absolute; right: -8px; opacity: 0; }
  .name:hover :global(svg) { opacity: .6; }
  .edit { width: 100%; max-width: 130px; padding: 3px 8px; text-align: center; }
  .moreb { margin: 26px auto 0; display: flex; }
  .none { display: flex; flex-direction: column; align-items: center; text-align: center; max-width: 400px; margin: 12vh auto 0; line-height: 1.7; }
  .go { background: var(--accent); color: var(--accent-text); font-weight: 600; padding: 9px 20px; border-radius: var(--radius-s); }
  .link { color: var(--accent); }
</style>
