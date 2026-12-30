/* Page background: liquid marbling printed through a halftone dot screen (one WebGL fragment shader).
   It sits on a fixed layer behind the whole site. Like the emc2 page field, the marbling drifts with the
   scroll at a quarter of the page speed while the dot screen stays put, so the background travels with
   the site. Toned down on purpose: dots are a dimmed accent on the page colour so content stays the focus. */
(() => {
  const host = document.querySelector('[data-halftone]');
  if (!host) return;

  const VERT = 'attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}';
  const FRAG = `precision highp float;
uniform vec2 uRes;uniform float uTime;uniform vec2 uMouse;uniform float uHover;uniform float uIntro;uniform float uCell;
uniform vec3 uGround;uniform vec3 uFlow;uniform vec3 uHot;uniform float uScroll;
float flow(vec2 p,float t){vec2 w=p*2.;for(int i=1;i<6;i++){float fi=float(i);
w+=vec2(.85/fi*sin(fi*w.y*1.2+t*.42+fi*2.3),.7/fi*cos(fi*w.x*1.05-t*.31+fi*1.1));}
float b=.5+.5*sin(w.x*2.6-w.y*1.7);return smoothstep(.15,1.,pow(b,2.2));}
void main(){float a=.5236;mat2 R=mat2(cos(a),-sin(a),sin(a),cos(a));
vec2 px=R*gl_FragCoord.xy;vec2 cell=floor(px/uCell);vec2 cc=(cell+.5)*uCell;
vec2 sh=vec2(0.,uScroll/uRes.y);vec2 cs=(cc*R-.5*uRes)/uRes.y+sh;vec2 p=(gl_FragCoord.xy-.5*uRes)/uRes.y+sh;
float I=flow(cs,uTime);float md=length(cs-sh-uMouse);
I=clamp(I+uHover*.55*exp(-md*md*14.),0.,1.);I*=uIntro;
float r=sqrt(I)*.54*uCell;float d=length(px-cc);float dotm=1.-smoothstep(r-1.,r+.6,d);
float g=flow(p,uTime)*uIntro;vec3 col=uGround+uFlow*g*.16;
vec3 ink=mix(uFlow,uHot,smoothstep(.7,1.,I)*.85);col=mix(col,ink,dotm);
vec2 uv=gl_FragCoord.xy/uRes;col*=mix(.6,1.,smoothstep(1.1,.3,length((uv-.5)*vec2(1.,1.25))));
gl_FragColor=vec4(col,1.);}`;

  const hex = (h) => {
    h = String(h || '').replace('#', '').trim();
    if (h.length === 3) h = h[0] + h[0] + h[1] + h[1] + h[2] + h[2];
    const n = parseInt(h.slice(0, 6), 16);
    return isNaN(n) ? [0, 0, 0] : [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255];
  };
  const rgbVar = (name, fallback) => {
    const v = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    const m = v.split(',').map((x) => parseFloat(x));
    return m.length === 3 && m.every((x) => !isNaN(x)) ? m.map((x) => x / 255) : hex(fallback);
  };
  const mix = (a, b, k) => a.map((x, i) => x + (b[i] - x) * k);

  const strength = parseFloat(host.dataset.strength || '0.5');
  const ground = rgbVar('--cl-background', '#040a0d');
  const accent = rgbVar('--cl-accent', '#00e5ff');
  const flowCol = mix(ground, accent, strength);
  const hotCol = mix(ground, hex('#7df9ff'), strength * 0.9);

  const cv = document.createElement('canvas');
  host.appendChild(cv);
  const gl = cv.getContext('webgl', { antialias: false, alpha: false, powerPreference: 'low-power' });
  if (!gl) { cv.remove(); return; }
  const compile = (type, src) => {
    const s = gl.createShader(type);
    gl.shaderSource(s, src);
    gl.compileShader(s);
    return gl.getShaderParameter(s, gl.COMPILE_STATUS) ? s : null;
  };
  const vs = compile(gl.VERTEX_SHADER, VERT);
  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const build = (frag) => {
    const fs = compile(gl.FRAGMENT_SHADER, frag);
    if (!vs || !fs) return null;
    const prog = gl.createProgram();
    gl.attachShader(prog, vs);
    gl.attachShader(prog, fs);
    gl.linkProgram(prog);
    const U = { prog, loc: gl.getAttribLocation(prog, 'p') };
    ['uRes', 'uTime', 'uMouse', 'uHover', 'uIntro', 'uCell', 'uGround', 'uFlow', 'uHot', 'uScroll'].forEach((n) => (U[n] = gl.getUniformLocation(prog, n)));
    return U;
  };
  const U = build(FRAG);
  if (!U) { cv.remove(); return; }
  gl.useProgram(U.prog);
  gl.enableVertexAttribArray(U.loc);
  gl.vertexAttribPointer(U.loc, 2, gl.FLOAT, false, 0, 0);
  gl.uniform3f(U.uGround, ...ground);
  gl.uniform3f(U.uFlow, ...flowCol);
  gl.uniform3f(U.uHot, ...hotCol);

  const reduce = matchMedia('(prefers-reduced-motion: reduce)');
  const size = { w: 1, h: 1, left: 0, top: 0, dpr: 1 };
  const ptr = { x: 0, y: 0, tx: 0, ty: 0, hover: 0, thover: 0 };
  const speed = 0.6;
  // Phones: the shader is the heaviest thing on the page for their GPU. There it doesn't follow the scroll (so a
  // scroll never needs a redraw), pauses while the page is moving, and draws at 30fps; the drift is slow enough.
  const touch = matchMedia('(pointer: coarse)').matches;
  const PARALLAX = touch ? 0 : 0.25;
  const minGap = touch ? 1000 / 31 : 0;
  let scrolling = false, scrollTimer = 0, lastDraw = 0;
  const dot = parseFloat(host.dataset.dot || '7');
  let raf = 0, running = false, onScreen = true, t = 0, last = performance.now();
  const start = performance.now();

  const draw = (now) => {
    const dt = Math.min(0.05, (now - last) / 1000);
    last = now;
    if (!reduce.matches) t += dt * speed;
    const intro = reduce.matches ? 1 : Math.min(1, Math.max(0, (now - start - 250) / 1800));
    ptr.x += (ptr.tx - ptr.x) * 0.06;
    ptr.y += (ptr.ty - ptr.y) * 0.06;
    ptr.hover += (ptr.thover - ptr.hover) * 0.05;
    gl.uniform2f(U.uRes, cv.width, cv.height);
    gl.uniform1f(U.uTime, t + 4);
    gl.uniform2f(U.uMouse, ptr.x, ptr.y);
    gl.uniform1f(U.uHover, reduce.matches ? 0 : ptr.hover * 0.6);
    gl.uniform1f(U.uIntro, 1 - Math.pow(1 - intro, 3));
    gl.uniform1f(U.uCell, Math.max(3, dot) * size.dpr);
    gl.uniform1f(U.uScroll, (reduce.matches ? 0 : scrollY) * PARALLAX * size.dpr);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  };
  const measure = () => {
    const r = cv.getBoundingClientRect();
    size.w = r.width; size.h = r.height; size.left = r.left; size.top = r.top;
    size.dpr = Math.min(parseFloat(host.dataset.dpr || '1.5'), Math.max(1, devicePixelRatio || 1));
    cv.width = Math.max(1, Math.round(r.width * size.dpr));
    cv.height = Math.max(1, Math.round(r.height * size.dpr));
    gl.viewport(0, 0, cv.width, cv.height);
    if (!running) draw(performance.now());
  };
  const loop = (now) => {
    if (now - lastDraw >= minGap) { lastDraw = now; draw(now); }
    raf = running ? requestAnimationFrame(loop) : 0;
  };
  const sync = () => {
    const want = onScreen && !document.hidden && !reduce.matches && !scrolling;
    if (want && !running) { running = true; last = performance.now(); raf = requestAnimationFrame(loop); }
    else if (!want && running) { running = false; cancelAnimationFrame(raf); draw(performance.now()); }
  };

  const area = host.hasAttribute('data-page') ? window : (host.closest('section') || host);
  const leaveFrom = host.hasAttribute('data-page') ? document.documentElement : area;
  area.addEventListener('pointermove', (e) => {
    if (size.h <= 0) return;
    const r = host.hasAttribute('data-page') ? { left: size.left, top: size.top, width: size.w, height: size.h } : cv.getBoundingClientRect();
    ptr.thover = 1;
    ptr.tx = (e.clientX - r.left - r.width / 2) / r.height;
    ptr.ty = (r.height / 2 - (e.clientY - r.top)) / r.height;
  }, { passive: true });
  leaveFrom.addEventListener('pointerleave', () => (ptr.thover = 0));

  new ResizeObserver(measure).observe(cv);
  new IntersectionObserver(([e]) => { onScreen = e.isIntersecting; sync(); }).observe(host);
  document.addEventListener('visibilitychange', sync);
  reduce.addEventListener('change', sync);
  if (touch) {
    addEventListener('scroll', () => {
      if (!scrolling) { scrolling = true; sync(); }
      clearTimeout(scrollTimer);
      scrollTimer = setTimeout(() => { scrolling = false; sync(); }, 180);
    }, { passive: true });
  }
  measure();
  sync();
  host.classList.add('is-on');
  if (host.hasAttribute('data-page')) document.documentElement.classList.add('has-pagebg');
})();
