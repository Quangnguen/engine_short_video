import init, { Engine } from './pkg/engine_wasm.js';
const W = 1080, H = 1920, LOOP = 90, FPS = 30;
const RENDER_DAEMON = 'http://127.0.0.1:7777'; // `cli serve` — only used by the export button
const IMAGE_URI = 'bg';
const AUDIO_URI = 'voice';
let eng, frame = 0, sel = null, fontBytes, imageBytes = null, imageMime = '', audioBytes = null, speed = 1, lastTickMs = null;
const canvas = document.getElementById('c'), ctx = canvas.getContext('2d');
const status = document.getElementById('status'), insp = document.getElementById('insp');
const src = document.getElementById('src'), errEl = document.getElementById('err'), runBtn = document.getElementById('run');
const textInput = document.getElementById('text'), runTextBtn = document.getElementById('runText');
const imageInput = document.getElementById('image'), imageName = document.getElementById('imageName'), clearImageBtn = document.getElementById('clearImage');
const exportBtn = document.getElementById('exportBtn'), exportOut = document.getElementById('exportOut');
const audioInput = document.getElementById('audio'), audioName = document.getElementById('audioName'), clearAudioBtn = document.getElementById('clearAudio');
const speedButtons = document.querySelectorAll('#speedRow button');
const runIdx = () => (sel && sel.startsWith('run:')) ? parseInt(sel.split(':')[1]) : null;
const btn = (label, fn) => { const b = document.createElement('button'); b.textContent = label; b.onclick = fn; return b; };

// Starting sentence — the same words the old hardcoded `Engine.demo()` used, now typed
// into the plain-text box like any other input instead of being baked into Rust.
const DEFAULT_TEXT = 'Tôi phát hiện';

function bytesToBase64(bytes) {
  let bin = '';
  for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
  return btoa(bin);
}

// One run per word (same default look — the user doesn't need to know the JSON schema to get
// something on screen, then can click any word to tweak color/size/animation via the inspector).
function textBlock(text) {
  const words = text.trim().split(/\s+/).filter(Boolean);
  return {
    type: 'textblock',
    blockWidth: 900,
    runs: words.map(word => ({
      text: word,
      sizeClass: 'med',
      fill: '#FFFFFF',
      anims: [{ target: 'word', preset: 'fadeUp', origin: 'baseline', stagger: 6 }],
    })),
  };
}

// Full-frame background layer referencing whatever got uploaded via set_image(IMAGE_URI, ...).
function imageLeaf() {
  return { type: 'image', x: 0, y: 0, w: W, h: H, uri: IMAGE_URI };
}

// Combine plain-text words and an optional uploaded image into one composition: image behind,
// text on top. An image alone (no words) or words alone (no image) both stay valid.
function buildComposition(text, hasImage) {
  const tb = textBlock(text);
  if (!hasImage) return tb;
  if (tb.runs.length === 0) return { children: [imageLeaf()] };
  return { children: [imageLeaf(), tb] };
}

function runFromInputs() {
  const text = textInput.value;
  const hasImage = !!imageBytes;
  if (!text.trim() && !hasImage) {
    errEl.textContent = 'nhập ít nhất một từ hoặc chọn một ảnh trước khi chạy';
    return;
  }
  const json = JSON.stringify(buildComposition(text, hasImage), null, 2);
  src.value = json; // keep the advanced editor in sync with what actually ran
  if (!loadComposition(json)) return;
  if (hasImage) {
    try {
      eng.set_image(IMAGE_URI, imageBytes);
    } catch (e) {
      errEl.textContent = 'ảnh không hợp lệ (chỉ hỗ trợ PNG/JPEG): ' + (e && e.message ? e.message : e);
    }
  }
}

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

// Swap in a new Engine built from `json`. `Engine.new()` rejects malformed/unexpected input
// with a catchable JS error (rather than panicking), so a bad edit just reports an error and
// keeps whatever composition was already playing.
function loadComposition(json) {
  let next;
  try {
    next = new Engine(json, fontBytes, W, H, FPS);
  } catch (e) {
    errEl.textContent = 'invalid composition: ' + (e && e.message ? e.message : e);
    return false;
  }
  eng = next;
  frame = 0;
  lastTickMs = null; // don't let time elapsed under the old composition apply to the new one
  sel = null;
  errEl.textContent = '';
  insp.style.display = 'none';
  status.textContent = 'playing — click a word to edit it';
  return true;
}

function onImageChosen() {
  const file = imageInput.files && imageInput.files[0];
  if (!file) return;
  file.arrayBuffer().then(buf => {
    imageBytes = new Uint8Array(buf);
    imageMime = file.type;
    imageName.textContent = file.name;
    clearImageBtn.style.display = '';
    runFromInputs();
  });
}

function clearImage() {
  imageBytes = null;
  imageMime = '';
  imageInput.value = '';
  imageName.textContent = '';
  clearImageBtn.style.display = 'none';
  runFromInputs();
}

// Audio never touches the WASM canvas (it's video-only, no audio playback) — it's only used by
// exportVideo() below, muxed into the mp4 natively via ffmpeg. So picking a file just stores the
// bytes; no re-render needed.
function onAudioChosen() {
  const file = audioInput.files && audioInput.files[0];
  if (!file) return;
  file.arrayBuffer().then(buf => {
    audioBytes = new Uint8Array(buf);
    audioName.textContent = file.name;
    clearAudioBtn.style.display = '';
  });
}

function clearAudio() {
  audioBytes = null;
  audioInput.value = '';
  audioName.textContent = '';
  clearAudioBtn.style.display = 'none';
}

// Ask the native `cli serve` daemon (real ffmpeg, runs outside the browser) to render the exact
// composition currently on screen — plus the uploaded image and/or audio, base64-encoded — into
// an actual mp4 file. The WASM canvas above only ever gives a silent, image-only live preview;
// this is the "produce a real video" step, and needs `cli serve <font>` running locally first.
// Note: the audio track is trimmed to the video's length (`frames`/`fps`, currently ~3s) — a
// longer voiceover gets cut off rather than extending the video, since there's no per-word timing
// wired up yet to make the video match the narration.
async function exportVideo() {
  exportOut.textContent = 'đang xuất video…';
  const media = {};
  if (imageBytes) media[IMAGE_URI] = bytesToBase64(imageBytes);
  if (audioBytes) media[AUDIO_URI] = bytesToBase64(audioBytes);
  const body = {
    composition: JSON.parse(src.value),
    w: W, h: H, fps: FPS, frames: LOOP,
    media,
    audio: audioBytes ? [{ regions: [{ uri: AUDIO_URI }] }] : [],
    return_bytes: true,
  };
  try {
    const res = await fetch(RENDER_DAEMON + '/render', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    const data = await res.json();
    if (!res.ok) throw new Error(data.error || ('HTTP ' + res.status));
    if (data.video) {
      const bin = atob(data.video);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      const url = URL.createObjectURL(new Blob([bytes], { type: 'video/mp4' }));
      exportOut.innerHTML = '';
      const a = document.createElement('a');
      a.href = url; a.download = 'mintube-export.mp4'; a.textContent = 'tải video (' + data.frames + ' khung, ' + data.durationMs + 'ms render)';
      exportOut.append(a);
    } else {
      exportOut.textContent = 'đã xuất: ' + data.path;
    }
  } catch (e) {
    exportOut.textContent = 'lỗi: không gọi được cli serve tại ' + RENDER_DAEMON + ' — hãy chạy `cargo run -p cli -- serve <font.ttf>` trước. (' + e.message + ')';
  }
}

async function main() {
  await init();
  fontBytes = new Uint8Array(await (await fetch('./BeVietnamPro-Regular.ttf')).arrayBuffer());
  canvas.width = W; canvas.height = H;
  textInput.value = DEFAULT_TEXT;
  runFromInputs();
  canvas.addEventListener('click', onClick);
  runTextBtn.addEventListener('click', runFromInputs);
  textInput.addEventListener('keydown', (ev) => { if (ev.key === 'Enter') runFromInputs(); });
  imageInput.addEventListener('change', onImageChosen);
  clearImageBtn.addEventListener('click', clearImage);
  audioInput.addEventListener('change', onAudioChosen);
  clearAudioBtn.addEventListener('click', clearAudio);
  runBtn.addEventListener('click', () => loadComposition(src.value));
  exportBtn.addEventListener('click', exportVideo);
  speedButtons.forEach(b => b.addEventListener('click', () => {
    speed = parseFloat(b.dataset.speed);
    speedButtons.forEach(x => x.classList.toggle('active', x === b));
  }));
  requestAnimationFrame(loop);
}
// Advance `frame` by real elapsed time (not by "one step per rAF callback") so playback speed
// stays correct regardless of how long a frame takes to render — e.g. a background image makes
// `eng.render()` costlier, which used to slow rAF's callback rate and made the animation itself
// appear to slow down. Now a slow frame just advances further (or gets skipped over) instead of
// stretching wall-clock time, matching the export path (which times frames by fps, not by CPU cost).
function loop(nowMs) {
  if (eng) {
    if (lastTickMs === null) lastTickMs = nowMs;
    const elapsedSec = (nowMs - lastTickMs) / 1000;
    lastTickMs = nowMs;
    frame = (frame + elapsedSec * FPS * speed) % LOOP;
    ctx.putImageData(new ImageData(new Uint8ClampedArray(eng.render(frame)), W, H), 0, 0);
    if (sel) { const s = JSON.parse(eng.selectables(frame)).find(x => x.id === sel); if (s) { ctx.strokeStyle = '#39f'; ctx.lineWidth = 5; ctx.strokeRect(s.x, s.y, s.w, s.h); } }
  } else {
    lastTickMs = null;
  }
  requestAnimationFrame(loop);
}
function onClick(ev) {
  if (!eng) return;
  const r = canvas.getBoundingClientRect();
  const x = (ev.clientX - r.left) / r.width * W, y = (ev.clientY - r.top) / r.height * H;
  const hits = JSON.parse(eng.selectables(frame)).filter(s => s.id.startsWith('run:') && x >= s.x && x <= s.x + s.w && y >= s.y && y <= s.y + s.h);
  sel = hits.length ? hits[hits.length - 1].id : null;
  status.textContent = sel ? ('selected: ' + sel + ' — tweak on the right') : 'no hit — click a word';
  buildInspector();
}
main().catch(e => { status.textContent = 'ERROR: ' + e; console.error(e); });
