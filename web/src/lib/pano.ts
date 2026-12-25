// Geometry and drawing for 360° pictures: two fisheye circles side by side (straight from the camera)
// or an equirectangular picture (exported by a stitching program). No library: one WebGL shader looks up
// every screen pixel on the sphere.
//
// Body frame: x right, y down, z along the first lens. The second lens looks the other way.

export type PanoKind = 'fisheye' | 'equirect';
/** Row-major 3x3. */
export type Mat3 = number[];

const RAD = Math.PI / 180;

export function mul(a: Mat3, b: Mat3): Mat3 {
  const o = new Array(9);
  for (let r = 0; r < 3; r++) for (let c = 0; c < 3; c++) o[r * 3 + c] = a[r * 3] * b[c] + a[r * 3 + 1] * b[3 + c] + a[r * 3 + 2] * b[6 + c];
  return o;
}
const rotX = (d: number): Mat3 => ((c, s) => [1, 0, 0, 0, c, -s, 0, s, c])(Math.cos(d * RAD), Math.sin(d * RAD));
const rotY = (d: number): Mat3 => ((c, s) => [c, 0, s, 0, 1, 0, -s, 0, c])(Math.cos(d * RAD), Math.sin(d * RAD));
export const rotZ = (d: number): Mat3 => ((c, s) => [c, -s, 0, s, c, 0, 0, 0, 1])(Math.cos(d * RAD), Math.sin(d * RAD));

/** One fisheye circle. Lengths are fractions of the picture's height, x counted from the left edge. */
export type Lens = { cx: number; cy: number; /** Per radian from the axis. */ f: number; yaw: number; pitch: number; roll: number; gain: [number, number, number] };
export type Rig = [Lens, Lens];

/** A circle's edge, half the picture's height from its centre, is about this far from the axis. */
const EDGE_DEG = 100;
/** What the radius in the camera's calibration string stands for. */
const CALIBRATED_DEG = 96;

const plain = (cx: number): Lens => ({ cx, cy: 0.5, f: 0.5 / (EDGE_DEG * RAD), yaw: 0, pitch: 0, roll: 0, gain: [1, 1, 1] });

/**
 * Starting point: the calibration that Insta360 cameras write into their files (ExifTool's "Parameters":
 * lens count, then radius, centre x, centre y, yaw, pitch, roll per lens, then width and height), or two
 * ordinary circles when there is none.
 */
export function rigFrom(parameters: unknown): Rig {
  const n = typeof parameters === 'string' ? parameters.trim().split(/[\s_]+/).map(Number) : [];
  const rig: Rig = [plain(0.5), plain(1.5)];
  if (n[0] !== 2 || n.length < 15 || n.slice(0, 15).some((v) => !isFinite(v))) return rig;
  const [w, h] = [n[13], n[14]];
  if (!(w > 0 && h > 0)) return rig;
  // The canvas is either both circles side by side or the picture of one lens.
  const both = w > h * 1.5;
  return rig.map((lens, i) => {
    const [r, x, y, yaw, pitch, roll] = n.slice(1 + i * 6, 7 + i * 6);
    let cx = x / h;
    if (!both || cx < i) cx += i;
    const cy = y / h;
    // The sensor's mounting is kept; the small rest is measured in the other direction.
    const turned = 2 * Math.round(roll / 90) * 90 - roll;
    if (Math.abs(cx - lens.cx) > 0.06 || Math.abs(cy - 0.5) > 0.06 || !(r / h > 0.35 && r / h < 0.7)) return { ...lens, roll: turned };
    return { ...lens, cx, cy, f: r / h / (CALIBRATED_DEG * RAD), yaw, pitch, roll: turned };
  }) as Rig;
}

/** Turns a direction in the body frame into the frame of lens 0 or 1 (z along its axis). */
export function lensMatrix(l: Lens, index: number): Mat3 {
  const pose = mul(rotX(l.pitch), rotY(l.yaw));
  return mul(rotZ(l.roll), index ? mul(rotX(180), pose) : pose);
}

type Pixels = { data: Uint8ClampedArray; width: number; height: number };

/**
 * Fit the two circles to each other. Both lenses see the ring around the seam, so the right turn of the
 * second lens and the right scale are those where the ring looks the same in both. This needs no knowledge
 * about the camera, and evens out the brightness of the two halves on the way.
 */
export function fitRig(px: Pixels, start: Rig): { rig: Rig; score: number } {
  const { data, width: w, height: h } = px;
  const AZ = 120;
  const BELT = [-5, -2.5, 0, 2.5, 5];
  const n = AZ * BELT.length;
  const dirs: [number, number, number][] = [];
  for (const b of BELT) for (let i = 0; i < AZ; i++) {
    const a = (i / AZ) * 2 * Math.PI;
    dirs.push([Math.cos(a) * Math.cos(b * RAD), Math.sin(a) * Math.cos(b * RAD), Math.sin(b * RAD)]);
  }
  const at = (l: Lens, index: number) => {
    const m = lensMatrix(l, index);
    return dirs.map(([x, y, z]) => {
      const qx = m[0] * x + m[1] * y + m[2] * z;
      const qy = m[3] * x + m[4] * y + m[5] * z;
      const qz = m[6] * x + m[7] * y + m[8] * z;
      const len = Math.hypot(qx, qy) || 1;
      const r = Math.acos(Math.max(-1, Math.min(1, qz))) * l.f;
      const px = Math.min(w - 1, Math.max(0, Math.round((l.cx + (r * qx) / len) * h)));
      const py = Math.min(h - 1, Math.max(0, Math.round((l.cy + (r * qy) / len) * h)));
      return (py * w + px) * 4;
    });
  };
  const luma = (idx: number[]) => Float32Array.from(idx, (i) => data[i] * 0.3 + data[i + 1] * 0.59 + data[i + 2] * 0.11);
  function likeness(p: Float32Array, q: Float32Array) {
    let sp = 0, sq = 0, pp = 0, qq = 0, pq = 0;
    for (let i = 0; i < n; i++) {
      sp += p[i]; sq += q[i]; pp += p[i] * p[i]; qq += q[i] * q[i]; pq += p[i] * q[i];
    }
    const vp = pp - (sp * sp) / n;
    const vq = qq - (sq * sq) / n;
    // Flat walls or darkness: nothing to compare.
    if (vp < n * 4 || vq < n * 4) return 0;
    return (pq - (sp * sq) / n) / Math.sqrt(vp * vq);
  }
  const variant = (roll: number, k: number): Rig => [{ ...start[0], f: start[0].f * k }, { ...start[1], f: start[1].f * k, roll }];
  const score = (rig: Rig, first = luma(at(rig[0], 0))) => likeness(first, luma(at(rig[1], 1)));

  let best = { rig: start, score: score(start) };
  // The recorded calibration is trusted unless something else fits clearly better.
  let bar = best.score + 0.08;
  const search = (rolls: number[], scales: number[]) => {
    for (const k of scales) {
      const first = luma(at(variant(0, k)[0], 0));
      for (const r of rolls) {
        const rig = variant(r, k);
        const s = score(rig, first);
        if (s > bar) {
          best = { rig, score: s };
          bar = s;
        }
      }
    }
  };
  const steps = (from: number, to: number, by: number) => Array.from({ length: Math.round((to - from) / by) + 1 }, (_, i) => from + i * by);
  search(steps(0, 357, 3), steps(0.9, 1.12, 0.02));
  // Whatever fits best so far, settle on the exact turn and scale next to it.
  bar = best.score + 0.002;
  {
    const k0 = best.rig[0].f / start[0].f;
    const r0 = best.rig[1].roll;
    search(steps(r0 - 3, r0 + 3, 0.5), steps(k0 - 0.08, k0 + 0.08, 0.01));
    const k1 = best.rig[0].f / start[0].f;
    search(steps(best.rig[1].roll - 0.4, best.rig[1].roll + 0.4, 0.1), steps(k1 - 0.01, k1 + 0.01, 0.0025));
  }
  if (best.score < 0.35) return { rig: start, score: best.score };

  const [i0, i1] = [at(best.rig[0], 0), at(best.rig[1], 1)];
  const gains = [0, 1, 2].map((c) => {
    let a = 1, b = 1;
    for (let i = 0; i < n; i++) {
      a += data[i0[i] + c];
      b += data[i1[i] + c];
    }
    return Math.min(1.35, Math.max(0.74, Math.sqrt(b / a)));
  });
  return {
    score: best.score,
    rig: [
      { ...best.rig[0], gain: gains as Lens['gain'] },
      { ...best.rig[1], gain: gains.map((g) => 1 / g) as Lens['gain'] }
    ]
  };
}

/** Horizontal angle to projection: straight lines stay straight up to about 90°, beyond that the view bends into a "small planet". */
export const bendOf = (fov: number) => Math.min(1, Math.max(0, (fov - 80) / 70));

const VERT = `#version 300 es
in vec2 p; out vec2 v;
void main() { v = p; gl_Position = vec4(p, 0., 1.); }`;

const FRAG = `#version 300 es
precision highp float;
in vec2 v; out vec4 o;
uniform sampler2D tex;
uniform mat3 view;        // screen ray -> body
uniform vec2 plane;       // half size of the picture plane
uniform float bend;       // 0 = ordinary lens, 1 = stereographic
uniform bool fisheye;
uniform mat3 lens[2];
uniform vec3 circle[2];   // centre x, centre y, scale; in picture heights
uniform vec3 gain[2];
uniform float aspect;
const float PI = 3.14159265;

vec4 through(int i, vec3 d, out float angle) {
  vec3 q = lens[i] * d;
  float len = length(q.xy);
  angle = atan(len, q.z);
  vec2 at = circle[i].xy + (len > 1e-6 ? q.xy / len : vec2(0.)) * angle * circle[i].z;
  vec2 uv = vec2(at.x / aspect, at.y);
  // Behind the lens the lookup means nothing; its derivatives must not blur the seam.
  return vec4(texture(tex, uv).rgb * gain[i], 1.);
}
void main() {
  // The eye sits "bend" behind the centre of the sphere.
  vec3 r = vec3(v.x * plane.x, -v.y * plane.y, 1.);
  float a = dot(r, r), b = bend, c = bend * bend - 1.;
  float t = (b + sqrt(b * b - a * c)) / a;
  vec3 d = normalize(view * (r * t - vec3(0., 0., bend)));
  if (fisheye) {
    float a0, a1;
    vec4 c0 = through(0, d, a0), c1 = through(1, d, a1);
    float w = smoothstep(-.055, .055, a1 - a0);
    o = vec4(mix(c1, c0, w).rgb, 1.);
  } else {
    float u = atan(d.x, d.z) / (2. * PI), y = asin(clamp(d.y, -1., 1.)) / PI + .5;
    // Two ways to write the same longitude: take the one that does not jump here.
    float u1 = fract(u + .5), u2 = fract(u) + .5;
    vec2 g1 = vec2(dFdx(u1), dFdy(u1)), g2 = vec2(dFdx(u2), dFdy(u2));
    vec2 g = dot(g1, g1) < dot(g2, g2) ? g1 : g2;
    o = vec4(textureGrad(tex, vec2(u1, y), vec2(g.x, dFdx(y)), vec2(g.y, dFdy(y))).rgb, 1.);
  }
}`;

export type Camera = { yaw: number; pitch: number; /** Degrees across the longer side. */ fov: number };

export class PanoRenderer {
  private gl: WebGL2RenderingContext;
  private prog: WebGLProgram;
  private tex: WebGLTexture;
  private loc: Record<string, WebGLUniformLocation | null> = {};
  private aspect = 2;
  readonly maxSize: number;

  constructor(private canvas: HTMLCanvasElement) {
    const gl = canvas.getContext('webgl2', { antialias: false, alpha: false, preserveDrawingBuffer: false });
    if (!gl) throw new Error('no WebGL 2');
    this.gl = gl;
    this.maxSize = gl.getParameter(gl.MAX_TEXTURE_SIZE);
    const prog = gl.createProgram()!;
    for (const [type, text] of [[gl.VERTEX_SHADER, VERT], [gl.FRAGMENT_SHADER, FRAG]] as const) {
      const s = gl.createShader(type)!;
      gl.shaderSource(s, text);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s) ?? 'shader');
      gl.attachShader(prog, s);
    }
    gl.linkProgram(prog);
    if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error(gl.getProgramInfoLog(prog) ?? 'shader');
    gl.useProgram(prog);
    this.prog = prog;
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    const p = gl.getAttribLocation(prog, 'p');
    gl.enableVertexAttribArray(p);
    gl.vertexAttribPointer(p, 2, gl.FLOAT, false, 0, 0);
    this.tex = gl.createTexture()!;
  }

  private at(name: string) {
    return (this.loc[name] ??= this.gl.getUniformLocation(this.prog, name));
  }

  upload(src: TexImageSource, w: number, h: number, still: boolean) {
    const gl = this.gl;
    this.aspect = w / h;
    gl.bindTexture(gl.TEXTURE_2D, this.tex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, src);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    if (still) gl.generateMipmap(gl.TEXTURE_2D);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, still ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
  }

  draw(kind: PanoKind, rig: Rig, cam: Camera, up: number) {
    const gl = this.gl;
    const { width: w, height: h } = this.canvas;
    gl.viewport(0, 0, w, h);
    const bend = bendOf(cam.fov);
    const half = (cam.fov / 2) * RAD;
    const edge = Math.sin(half) / (Math.cos(half) + bend);
    const long = Math.max(w, h);
    // Columns of view * r: GLSL wants column-major, hence transpose = true for the row-major matrices.
    const view = mul(rotZ(up), mul(rotY(cam.yaw), rotX(cam.pitch)));
    gl.uniformMatrix3fv(this.at('view'), true, view);
    // Plane at distance 1 in front of the sphere's centre, seen from "bend" behind it.
    gl.uniform2f(this.at('plane'), (edge * w) / long, (edge * h) / long);
    gl.uniform1f(this.at('bend'), bend);
    gl.uniform1i(this.at('fisheye'), kind === 'fisheye' ? 1 : 0);
    gl.uniform1f(this.at('aspect'), this.aspect);
    if (kind === 'fisheye') {
      gl.uniformMatrix3fv(this.at('lens'), true, [...lensMatrix(rig[0], 0), ...lensMatrix(rig[1], 1)]);
      gl.uniform3fv(this.at('circle'), rig.flatMap((l) => [l.cx, l.cy, l.f]));
      gl.uniform3fv(this.at('gain'), rig.flatMap((l) => l.gain));
    }
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  dispose() {
    this.gl.deleteTexture(this.tex);
    this.gl.getExtension('WEBGL_lose_context')?.loseContext();
  }
}
