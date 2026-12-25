<script lang="ts">
  // A look around the library: this day in other years, people, places, kinds, things, what is new.
  import { goto } from '$app/navigation';
  import { api, smart, thumbUrl, faceUrl, type City, type Facet, type Person, type TimelineAsset } from '$lib/api';
  import { filter, kindNames, type Filter } from '$lib/filter.svelte';
  import { live } from '$lib/live.svelte';
  import { openViewer } from '$lib/viewer-state.svelte';
  import MemoryStrip from '$lib/MemoryStrip.svelte';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';

  let people = $state.raw<Person[]>([]);
  let cities = $state.raw<City[]>([]);
  let kinds = $state.raw<Facet[]>([]);
  let years = $state.raw<Facet[]>([]);
  let recent = $state.raw<TimelineAsset[]>([]);
  let favorites = $state.raw<{ total: number; items: TimelineAsset[] }>({ total: 0, items: [] });
  let clip = $state(false);
  let noMemories = $state(false);
  let ready = $state(false);
  let error = $state('');

  $effect(() => {
    live.tick;
    load();
  });
  // Each part shows up when it is there; one that fails is left out.
  async function load() {
    const part = <T,>(job: Promise<T>, set: (v: T) => void) => job.then(set).catch((e) => (error = String(e)));
    error = '';
    await Promise.all([
      part(smart.people(), (r) => (people = r.people.slice(0, 16))),
      part(api.places(), (r) => (cities = r.slice(0, 12))),
      part(api.facets(), (f) => ((kinds = f.kind ?? []), (years = (f.year ?? []).filter((y) => y.value !== '(none)')))),
      part(api.list('order=added&limit=12'), (r) => (recent = r.items)),
      part(api.list('favorite=1&limit=12'), (r) => (favorites = r)),
      part(smart.status(), (s) => (clip = s.settings.clip && s.tasks.clip.installed))
    ]);
    ready = true;
  }
  function open(f: Filter) {
    filter.f = f;
    goto('/');
  }
  const things = ['日落', '雪山', '大海', '花', '猫', '狗', '美食', '生日', '烟花', '夜景', '婚礼', '演唱会', '宝宝', '汽车', '文件和票据', '截图'];
  const ids = (l: TimelineAsset[]) => l.map((a) => a.id);
</script>

{#snippet head(title: string, more?: string, onmore?: () => void)}
  <div class="h">
    <h2>{title}</h2>
    {#if more}<a class="link" href={more}>全部<ChevronRight size={14} /></a>{:else if onmore}<button class="link" onclick={onmore}>全部<ChevronRight size={14} /></button>{/if}
  </div>
{/snippet}
{#snippet strip(list: TimelineAsset[])}
  <div class="row">
    {#each list as a (a.id)}<button class="tile" onclick={() => openViewer(a.id, ids(list))} aria-label="打开"><img src={thumbUrl(a.id)} alt="" loading="lazy" /></button>{/each}
  </div>
{/snippet}

<div class="page-pad">
  <h1 class="page-title">探索</h1>
  {#if error}<p class="bad small">{error}</p>{/if}
  {#if ready && !recent.length && !error}<p class="muted">还没有素材。到 <a class="link" href="/settings">素材与设置</a> 添加文件夹。</p>{/if}

  <MemoryStrip onempty={() => (noMemories = true)} />
  {#if noMemories && recent.length}<p class="muted small">往年的今天没有照片。有的时候，会出现在这里和时间轴的最上面。</p>{/if}

  {#if people.length}
    {@render head('人物', '/people')}
    <div class="row">
      {#each people as p (p.id)}
        <button class="person" onclick={() => open({ person: [String(p.id)] })}>
          {#if p.face}<img src={faceUrl(p.face)} alt="" loading="lazy" />{/if}
          <span class:muted={!p.name}>{p.name || '未命名'}</span>
        </button>
      {/each}
    </div>
  {/if}

  {#if cities.length}
    {@render head('地点', '/places')}
    <div class="row">
      {#each cities as c (c.path)}
        <button class="city" onclick={() => open({ place: [c.path] })}>
          <img src={thumbUrl(c.cover)} alt="" loading="lazy" />
          <span class="cap"><b>{c.city || c.state || c.country}</b><span class="tnum">{c.count.toLocaleString()} 项</span></span>
        </button>
      {/each}
    </div>
  {/if}

  {#if clip}
    {@render head('事物', '/search')}
    <div class="chips">{#each things as t}<a class="chip" href="/search?text={encodeURIComponent(t)}">{t}</a>{/each}</div>
  {/if}

  {#if kinds.length}
    {@render head('类型')}
    <div class="chips">
      {#each kinds as k (k.value)}<button class="chip" onclick={() => open({ kind: [k.value] })}>{kindNames[k.value] ?? k.label}<span class="cnt">{k.count.toLocaleString()}</span></button>{/each}
    </div>
  {/if}
  {#if years.length > 1}
    {@render head('年份')}
    <div class="chips">
      {#each years as y (y.value)}<button class="chip" onclick={() => open({ from: y.value, to: y.value })}>{y.value}<span class="cnt">{y.count.toLocaleString()}</span></button>{/each}
    </div>
  {/if}

  {#if favorites.items.length}
    {@render head('收藏', undefined, () => open({ favorite: true }))}
    {@render strip(favorites.items)}
  {/if}
  {#if recent.length}
    {@render head('最近添加', '/recent')}
    {@render strip(recent)}
  {/if}
</div>

<style>
  .h { display: flex; align-items: center; justify-content: space-between; margin: 26px 0 10px; }
  h2 { font-size: 17px; margin: 0; }
  .link { display: inline-flex; align-items: center; color: var(--accent); font-size: 13px; }
  .row { display: flex; gap: 10px; overflow-x: auto; padding-bottom: 6px; }
  :global(.compact) .row { scrollbar-width: none; margin-right: -16px; padding-right: 16px; }
  .person { flex: none; width: 88px; flex-direction: column; gap: 6px; padding: 0; border: 0; background: none; font-size: 13px; }
  .person:hover:not(:disabled) { background: none; color: var(--accent); }
  .person img { width: 80px; height: 80px; border-radius: 50%; object-fit: cover; }
  .person span { max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .city { position: relative; flex: none; width: 170px; height: 120px; padding: 0; border: 0; border-radius: 14px; overflow: hidden; }
  .city img, .tile img { width: 100%; height: 100%; object-fit: cover; }
  .cap { position: absolute; inset: auto 0 0; display: flex; justify-content: space-between; align-items: baseline; gap: 6px; padding: 26px 12px 9px; color: #fff; font-size: 12px;
    background: linear-gradient(transparent, rgba(0, 0, 0, .65)); }
  .cap b { font-size: 14px; overflow: hidden; text-overflow: ellipsis; }
  .tile { flex: none; width: 120px; height: 120px; padding: 0; border: 0; border-radius: 12px; overflow: hidden; }
  .chips { display: flex; flex-wrap: wrap; gap: 8px; }
</style>
