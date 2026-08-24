import init, { Engine } from './pkg/engine_wasm.js';
const W = 1080, H = 1920, LOOP = 90;
let eng, frame = 0, sel = null;
const canvas = document.getElementById('c'), ctx = canvas.getContext('2d');
const status = document.getElementById('status'), insp = document.getElementById('insp');
const runIdx = () => (sel && sel.startsWith('run:')) ? parseInt(sel.split(':')[1]) : null;
const btn = (label, fn) => { const b = document.createElement('button'); b.textContent = label; b.onclick = fn; return b; };

function buildInspector() {
  const i = runIdx();
  if (i === null) { insp.style.display = 'none'; return; }
  insp.style.display = 'block'; insp.innerHTML = '';
  const title = document.createElement('div'); title.className = 'row'; title.innerHTML = `<b>${sel}</b>`; insp.append(title);
  const addRow = (label, items) => { const d = document.createElement('div'); d.className = 'row'; d.append(label + ' '); items.forEach(x => d.append(x)); insp.append(d); };
  addRow('color', ['#FFFFFF','#FF4444','#1AD67D','#FFD23F','#3AA0FF','#FF5FA2'].map(hex => {
    const s = document.createElement('span'); s.className = 'sw'; s.style.background = hex;
    s.title = hex; s.onclick = () => eng.set_run_fill(i, hex); return s;
  }));
  addRow('size', ['small','med','big','huge'].map(sz => btn(sz, () => eng.set_run_size(i, sz))));
  addRow('anim', ['fadeUp','fadeIn','slideUp','zoomIn','backInUp'].map(p => btn(p, () => { eng.set_run_preset(i, p); frame = 0; })));
}

async function main() {
  await init();
  const fontBytes = new Uint8Array(await (await fetch('./BeVietnamPro-Regular.ttf')).arrayBuffer());
  eng = Engine.demo(fontBytes, W, H, 30.0);
  canvas.width = W; canvas.height = H;
  canvas.addEventListener('click', onClick);
  status.textContent = 'playing — click a word to edit it';
  requestAnimationFrame(loop);
}
function loop() {
  ctx.putImageData(new ImageData(new Uint8ClampedArray(eng.render(frame)), W, H), 0, 0);
  if (sel) { const s = JSON.parse(eng.selectables(frame)).find(x => x.id === sel); if (s) { ctx.strokeStyle = '#39f'; ctx.lineWidth = 5; ctx.strokeRect(s.x, s.y, s.w, s.h); } }
  frame = (frame + 1) % LOOP; requestAnimationFrame(loop);
}
function onClick(ev) {
  const r = canvas.getBoundingClientRect();
  const x = (ev.clientX - r.left) / r.width * W, y = (ev.clientY - r.top) / r.height * H;
  const hits = JSON.parse(eng.selectables(frame)).filter(s => s.id.startsWith('run:') && x >= s.x && x <= s.x + s.w && y >= s.y && y <= s.y + s.h);
  sel = hits.length ? hits[hits.length - 1].id : null;
  status.textContent = sel ? ('selected: ' + sel + ' — tweak on the right') : 'no hit — click a word';
  buildInspector();
}
main().catch(e => { status.textContent = 'ERROR: ' + e; console.error(e); });
