<script lang="ts">
  import type { Privacy } from './api';
  let { privacy }: { privacy: Privacy } = $props();
  const parts = $derived([
    privacy.gps === 'exact' ? '精确位置' : privacy.gps === 'approx' ? '位置约 1 公里精度' : '不含位置',
    privacy.paths === 'full' ? '含完整路径' : privacy.paths === 'folder' ? '含文件夹和文件名' : '不含文件名',
    privacy.camera ? '含设备参数' : '不含设备',
    privacy.images ? `附 ${privacy.image_edge}px 预览图` : '不附图片'
  ]);
</script>

<p class="privacy">
  <span aria-hidden="true">🔒</span>
  交给 AI 的内容：{parts.join(' · ')}。原文件不会离开这台电脑。<a href="/ai/settings">修改</a>
</p>

<style>
  .privacy { font-size: 12px; color: var(--muted); margin: 14px 0 0; line-height: 1.6; }
  a { color: var(--accent); margin-left: 4px; }
</style>
