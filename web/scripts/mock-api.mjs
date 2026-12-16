// Fake Alight API for UI work without a real library: `node scripts/mock-api.mjs [count]`
// then `pnpm dev` (vite proxies /api to 127.0.0.1:7878). Data is deterministic; thumbnails are SVG.
import http from 'node:http';

const N = Number(process.argv[2] ?? 230000);
let seed = 42;
const rnd = () => ((seed = (seed * 1664525 + 1013904223) >>> 0) / 2 ** 32);
const pick = (a) => a[Math.floor(rnd() * a.length)];

const models = ['iPhone 15 Pro', 'ILCE-7M4', 'EOS R6', 'X-T5', 'DC-S5', 'Pixel 8', 'Insta360 X3', null];
const ratios = [[4, 3], [3, 4], [16, 9], [9, 16], [3, 2], [2, 3], [1, 1], [2, 1]];
const places = [[31.23, 121.47], [39.9, 116.4], [35.68, 139.69], [22.54, 114.06], [30.57, 104.07], [48.85, 2.35], [25.03, 121.56]];

const assets = [];
const start = Date.UTC(2008, 0, 1);
const end = Date.UTC(2026, 11, 10);
for (let i = 0; i < N; i++) {
  // Bursty days: clusters of photos on the same day.
  const t = start + Math.pow(rnd(), 0.6) * (end - start);
  const [rw, rh] = pick(ratios);
  const kind = rnd() < 0.08 ? 'video' : rnd() < 0.05 ? 'live' : rnd() < 0.01 ? 'pano360' : 'photo';
  const gps = rnd() < 0.4 ? pick(places) : null;
  assets.push({
    id: i + 1,
    kind,
    taken: rnd() < 0.002 ? null : new Date(t).toISOString().slice(0, 19),
    date_source: rnd() < 0.05 ? 'mtime' : 'exif',
    w: rw * 1000,
    h: rh * 1000,
    duration_ms: kind === 'video' ? Math.floor(rnd() * 300000) : null,
    thumb: true,
    favorite: rnd() < 0.02,
    online: rnd() > 0.03,
    model: pick(models),
    lat: gps ? gps[0] + (rnd() - 0.5) * 0.4 : null,
    lon: gps ? gps[1] + (rnd() - 0.5) * 0.4 : null,
    folder: `Photos/${new Date(t).getUTCFullYear()}/${pick(['手机', '相机', '旅行', '家庭'])}`
  });
}
assets.sort((a, b) => (b.taken ?? '').localeCompare(a.taken ?? ''));
const byMonth = new Map();
for (const a of assets) {
  const m = a.taken ? a.taken.slice(0, 7) : 'unknown';
  if (!byMonth.has(m)) byMonth.set(m, []);
  byMonth.get(m).push(a);
}
const byId = new Map(assets.map((a) => [a.id, a]));

// Enough families for two pages in the default library, with both paired media and sidecars.
const duplicateFolders = ['E:\\Photos\\2020', 'K:\\Backup\\手机\\很长的路径名称'];
const stackedGroups = Array.from({ length: Math.min(120, Math.floor(assets.length / 2)) }, (_, i) => {
  const formats = i % 2 === 0
    ? [['DNG', 24_000_000], ['JPG', 4_500_000], ['XMP', 800]]
    : [['HEIC', 3_000_000], ['MOV', 2_200_000]];
  const copies = assets.slice(i * 2, i * 2 + 2);
  const bothOnline = copies.every((a) => a.online);
  const stacks = copies.map((asset, copy) => {
    const id = i * 10 + copy * 4 + 1;
    const files = formats.map(([ext, size], part) => ({
      file_id: id + part,
      name: `IMG_${i + 1}.${ext}`,
      size,
      group_id: ext === 'XMP' ? null : i * 10 + part + 1,
      sidecar: ext === 'XMP'
    }));
    return {
      id, asset_id: asset.id, folder: duplicateFolders[copy], files, online: asset.online,
      blocked: !asset.online ? '硬盘离线' : bothOnline ? null : `${files[0].name} 仅此一份可用`,
      suggested_keep: copy === 0 || !bothOnline
    };
  });
  const bytes = bothOnline ? stacks[1].files.reduce((n, file) => n + file.size, 0) : 0;
  return { id: stacks[0].id, stacks, bytes };
}).sort((a, b) => b.bytes - a.bytes || a.id - b.id);
const stackedBytes = stackedGroups.reduce((total, group) => total + group.bytes, 0);

function matches(a, q) {
  const kind = q.get('kind');
  if (kind && !kind.split('|').includes(a.kind)) return false;
  const model = q.get('model');
  if (model && !model.split('|').includes(a.model ?? '(none)')) return false;
  if (q.get('gps') === 'yes' && a.lat === null) return false;
  if (q.get('gps') === 'no' && a.lat !== null) return false;
  if (q.get('favorite') && !a.favorite) return false;
  const from = q.get('from');
  const to = q.get('to');
  if (from && (a.taken ?? '') < from) return false;
  if (to && (a.taken ?? '9999') > to + '\uffff') return false;
  const s = q.get('q');
  if (s && !a.folder.includes(s) && !String(a.id).includes(s)) return false;
  return true;
}
const brief = ({ model, lat, lon, folder, ...b }) => b;
const tagFacet = [{ value: '1', label: '旅行', count: 1200 }, { value: '2', label: '家人', count: 860 }];

function svg(id, big) {
  const a = byId.get(id);
  const hue = (id * 47) % 360;
  const w = a ? a.w / (big ? 4 : 20) : 200;
  const h = a ? a.h / (big ? 4 : 20) : 200;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}">
<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="hsl(${hue},55%,55%)"/><stop offset="1" stop-color="hsl(${(hue + 60) % 360},45%,25%)"/></linearGradient></defs>
<rect width="100%" height="100%" fill="url(#g)"/><text x="50%" y="55%" font-size="${Math.min(w, h) / 5}" text-anchor="middle" fill="rgba(255,255,255,.7)" font-family="sans-serif">${id}</text></svg>`;
}

const json = (res, v) => {
  res.writeHead(200, { 'content-type': 'application/json' });
  res.end(JSON.stringify(v));
};
const body = (req) => new Promise((r) => { let s = ''; req.on('data', (c) => (s += c)); req.on('end', () => r(s ? JSON.parse(s) : {})); });

http
  .createServer(async (req, res) => {
    const u = new URL(req.url, 'http://x');
    const q = u.searchParams;
    const p = u.pathname;
    let m;
    if (p === '/api/status')
      return json(res, {
        progress: { running: false, stage: '', done: 0, total: 0, last_error: null, log: [] },
        counts: { assets: N, files: N + 1000, with_gps: assets.filter((a) => a.lat !== null).length, missing_files: 0, thumbs_failed: 3, duplicate_groups: 12, quarantined_files: 0, quarantined_bytes: 0 },
        tools: { exiftool: 'C:\\Tools\\exiftool.exe', ffmpeg: null }
      });
    if (p === '/api/timeline/months') {
      const out = [];
      for (const [month, list] of byMonth) {
        const c = list.filter((a) => matches(a, q)).length;
        if (c) out.push({ month, count: c });
      }
      return json(res, out);
    }
    if ((m = p.match(/^\/api\/timeline\/month\/(.+)$/))) {
      await new Promise((r) => setTimeout(r, 120));
      return json(res, (byMonth.get(m[1]) ?? []).filter((a) => matches(a, q)).map(brief));
    }
    if (p === '/api/assets/brief') {
      const { ids } = await body(req);
      return json(res, ids.map((i) => byId.get(i)).filter(Boolean).map(brief));
    }
    if ((m = p.match(/^\/api\/assets\/(\d+)\/(thumb|view)$/))) {
      res.writeHead(200, { 'content-type': 'image/svg+xml', 'cache-control': 'max-age=3600' });
      return res.end(svg(Number(m[1]), m[2] === 'view'));
    }
    if ((m = p.match(/^\/api\/assets\/(\d+)$/))) {
      const a = byId.get(Number(m[1]));
      return json(res, {
        asset: { id: a.id, kind: a.kind, taken_at_local: a.taken, tz_offset_min: 480, date_source: a.date_source, date_confidence: 1, width: a.w, height: a.h, duration_ms: a.duration_ms, latitude: a.lat, longitude: a.lon, make: a.model ? 'Maker' : null, model: a.model, lens: a.model ? '24-70mm F2.8' : null, favorite: a.favorite, iso: 200, f_number: 2.8, exposure_s: 1 / 250, focal_mm: 35 },
        files: [{ id: a.id, path: `E:\\${a.folder.replaceAll('/', '\\')}\\IMG_${a.id}.JPG`, name: `IMG_${a.id}.JPG`, ext: 'jpg', media_class: a.kind === 'video' ? 'video' : 'image', role: 'primary', size: 4_200_000, mtime: a.taken, state: 'present', volume_label: 'Photos', online: a.online, metadata: { 'EXIF:Make': 'Maker', 'EXIF:Model': a.model, 'EXIF:ISO': 200 } }]
      });
    }
    if (p === '/api/assets') {
      const list = assets.filter((a) => matches(a, q));
      const off = Number(q.get('offset') ?? 0);
      const lim = Number(q.get('limit') ?? 300);
      return json(res, { total: list.length, items: list.slice(off, off + lim).map((a) => ({ ...brief(a), name: `IMG_${a.id}.JPG` })) });
    }
    if (p === '/api/facets') {
      const count = (f) => {
        const c = new Map();
        for (const a of assets) if (matches(a, q)) c.set(f(a), (c.get(f(a)) ?? 0) + 1);
        return [...c].sort((x, y) => y[1] - x[1]).map(([value, count]) => ({ value: String(value), label: String(value), count }));
      };
      return json(res, { kind: count((a) => a.kind), model: count((a) => a.model ?? '(none)'), lens: [], ext: count(() => 'jpg'), tag: tagFacet, year: count((a) => a.taken?.slice(0, 4) ?? '(none)').sort((a, b) => b.value.localeCompare(a.value)), gps: count((a) => (a.lat === null ? 'no' : 'yes')) });
    }
    if (p === '/api/folders') {
      const dir = q.get('dir') ?? '';
      const kids = new Map();
      for (const a of assets) {
        if (dir && !a.folder.startsWith(dir + '/') && a.folder !== dir) continue;
        const rest = dir ? a.folder.slice(dir.length + 1) : a.folder;
        const name = rest.split('/')[0];
        if (!name) continue;
        const k = kids.get(name) ?? { vol: 1, dir: dir ? `${dir}/${name}` : name, name, count: 0, cover: a.id, online: true };
        k.count++;
        kids.set(name, k);
      }
      return json(res, { children: [...kids.values()], here: assets.filter((a) => a.folder === dir).length });
    }
    if (p === '/api/map/points') return json(res, assets.filter((a) => a.lat !== null && matches(a, q)).map((a) => [a.id, a.lat, a.lon]));
    if (p === '/api/duplicates' && q.get('stacked') === 'true') {
      const offset = Math.max(0, Number(q.get('offset') ?? 0));
      const limit = Math.min(500, Math.max(1, Number(q.get('limit') ?? 100)));
      return json(res, { total: stackedGroups.length, wasted_bytes: stackedBytes, groups: stackedGroups.slice(offset, offset + limit) });
    }
    if (p === '/api/duplicates') {
      const groups = [1, 2].map((id) => ({
        id,
        size: 4_500_000,
        members: duplicateFolders.map((folder, copy) => ({
          file_id: id * 10 + copy,
          asset_id: assets[id]?.id ?? null,
          path: `${folder}\\IMG_${id}.JPG`,
          suggested_keep: copy === 0,
          online: true
        }))
      }));
      return json(res, { total: 2, wasted_bytes: 9_000_000, groups });
    }
    if (p === '/api/ops') return json(res, [{ id: 1, kind: 'move', status: 'done', undo_of: null, note: '整理旅行照片', created_at: '2026-12-11T10:00:00Z', finished_at: '2026-12-11T10:00:05Z', files: 24, done: 24, failed: 0, bytes: 120_000_000 }]);
    if (p === '/api/tags' && req.method === 'GET') return json(res, [{ id: 1, name: '旅行', color: null, count: 1200 }, { id: 2, name: '家人', color: null, count: 860 }, { id: 3, name: '猫', color: null, count: 340 }]);
    if (p === '/api/albums' && req.method === 'GET') return json(res, [{ id: 1, name: '2023 京都', count: 412, cover: assets[100].id }, { id: 2, name: '毕业典礼', count: 88, cover: assets[2000].id }]);
    if (req.method !== 'GET' && /^\/api\/(tags|albums|assets\/(tags|update))/.test(p)) return json(res, { ok: true, id: 9 });
    if (p === '/api/roots') return json(res, [{ id: 1, path: 'E:\\Photos', volume_label: 'Photos', online: true, files: N, last_scan_at: '2026-12-12T08:00:00Z' }]);
    res.writeHead(404, { 'content-type': 'application/json' });
    res.end('{"error":"mock: not found"}');
  })
  .listen(7878, '127.0.0.1', () => console.log(`mock api with ${N} assets on :7878`));
