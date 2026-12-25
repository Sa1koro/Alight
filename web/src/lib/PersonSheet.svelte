<script lang="ts">
  // Say who a face belongs to: rename the person, pick somebody else, or nobody.
  import { smart, faceUrl, type Face } from './api';
  import { toast } from './ui.svelte';
  import { live } from './live.svelte';
  import { people, loadPeople } from './people.svelte';
  import Sheet from './Sheet.svelte';
  import UserX from '@lucide/svelte/icons/user-x';

  let { face, onclose }: { face: Face; onclose: (changed: boolean) => void } = $props();

  // svelte-ignore state_referenced_locally
  let text = $state(face.name);
  let busy = $state(false);
  let input = $state<HTMLInputElement>();
  loadPeople(true);
  $effect(() => {
    setTimeout(() => input?.select(), 50);
  });

  const typed = $derived(text.trim());
  const others = $derived(
    people.list.filter((p) => p.id !== face.person && (!typed || typed === face.name || p.name.toLowerCase().includes(typed.toLowerCase()))).slice(0, 40)
  );

  async function run(job: () => Promise<unknown>, done: string) {
    busy = true;
    try {
      await job();
      toast(done);
      live.tick++;
      loadPeople(true);
      onclose(true);
    } catch (e) {
      toast(String(e), 'error');
    }
    busy = false;
  }
  /** The typed name: for the whole person if there is one, else a new person with this face. */
  function rename() {
    if (!typed || typed === face.name) return;
    const same = people.list.find((p) => p.name === typed && p.id !== face.person);
    const person = face.person;
    if (person && same) {
      if (!confirm(`已经有一个“${typed}”了。把这两个人合并成一个？\n\n合并后不能自动拆开。如果只有这张脸认错了，点“取消”，再从下面选“${typed}”。`)) return;
      run(() => smart.merge(same.id, [person]), `已合并到“${typed}”`);
    } else if (person) run(() => smart.updatePerson(person, { name: typed }), `已命名为“${typed}”`);
    else if (same) run(() => smart.assign([face.id], same.id), `已归到“${typed}”`);
    else run(() => smart.assign([face.id], 0, typed), `已添加“${typed}”`);
  }
</script>

<Sheet title="这是谁？" onclose={() => onclose(false)} width={480}>
  <div class="top">
    <img src={faceUrl(face.id)} alt="" />
    <form onsubmit={(e) => (e.preventDefault(), rename())}>
      <input bind:this={input} bind:value={text} placeholder="名字" enterkeyhint="done" />
      <button class="primary" disabled={busy || !typed || typed === face.name}>{face.person ? '命名' : '添加'}</button>
    </form>
  </div>
  {#if face.person}<p class="muted small">名字会用在这个人的所有照片上。如果只是这张脸认错了，请在下面选对的人。</p>{/if}
  {#if others.length}
    <h4>{face.person ? '这张脸其实是' : '或者是'}</h4>
    <div class="grid">
      {#each others as p (p.id)}
        <button disabled={busy} onclick={() => run(() => smart.assign([face.id], p.id), p.name ? `已归到“${p.name}”` : '已改到另一个人')}>
          {#if p.face}<img src={faceUrl(p.face)} alt="" loading="lazy" />{/if}
          <span class:muted={!p.name}>{p.name || '未命名'}</span>
        </button>
      {/each}
    </div>
  {/if}
  {#if face.person}
    <button class="none" disabled={busy} onclick={() => run(() => smart.assign([face.id], null), '已移出，以后不会再自动归进来')}><UserX size={16} />都不是，移出这个人物</button>
  {/if}
</Sheet>

<style>
  .top { display: flex; gap: 14px; align-items: center; }
  .top img { width: 72px; height: 72px; border-radius: 50%; object-fit: cover; }
  form { display: flex; gap: 8px; flex: 1; min-width: 0; }
  input { flex: 1; }
  h4 { font-size: 12px; color: var(--muted); margin: 18px 0 8px; font-weight: 600; }
  .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(72px, 1fr)); gap: 12px 6px; }
  .grid button { flex-direction: column; gap: 5px; padding: 4px 0; background: none; border: 0; font-size: 12.5px; min-width: 0; }
  .grid img { width: 56px; height: 56px; border-radius: 50%; object-fit: cover; }
  .grid span { max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .none { margin-top: 18px; }
</style>
