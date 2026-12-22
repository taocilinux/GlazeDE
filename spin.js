/* The Glaze mark as a solid, turning slowly in plain text. Its faces are glazed
   (celadon, with a pale shine) and its sides are bare clay, like a pot.
   The shape is read from assets/glaze-mark.svg. No libraries. */
(function () {
  var box = document.querySelector('.spin'), still = matchMedia('(prefers-reduced-motion: reduce)');
  if (!box) return;
  var COLS = 84, ROWS = 50, N = 170, TURN = 6.5, RAMP_UP = 3.4; // characters, samples across the mark, seconds a turn, how much faster edge on than face on
  var RAMP = '.,:-=+*oa#%@', pens = ['side', 'face', 'shine'], points, pres, angle = -0.55, last = 0, frame = 0, seen = true;
  var light = unit([-0.55, -0.65, 0.8]), half = unit([-0.55, -0.65, 1.8]); // half way between the light and the eye
  function unit(v) { var l = Math.hypot(v[0], v[1], v[2]); return [v[0] / l, v[1] / l, v[2] / l]; }

  // Flat list of x, y, z, normal x, y, z, 1 for a side.
  function solid(d) {
    var c = document.createElement('canvas'), g = c.getContext('2d', { willReadFrequently: true });
    c.width = c.height = N + 2; g.setTransform(N / 220, 0, 0, N / 220, 1 - 18 * N / 220, 1 - 18 * N / 220);
    g.fill(new Path2D(d));
    var w = N + 2, px = g.getImageData(0, 0, w, w).data, deep = new Float32Array(w * w), i, x, y, out = [];
    // How far inside the edge each sample is, in two sweeps.
    for (i = 0; i < w * w; i++) deep[i] = px[i * 4 + 3] > 127 ? 99 : 0;
    function near(i, j, s) { if (deep[j] + s < deep[i]) deep[i] = deep[j] + s; }
    for (y = 1; y < w - 1; y++) for (x = 1; x < w - 1; x++) { i = y * w + x; near(i, i - 1, 1); near(i, i - w, 1); near(i, i - w - 1, 1.41); near(i, i - w + 1, 1.41); }
    for (y = w - 2; y > 0; y--) for (x = w - 2; x > 0; x--) { i = y * w + x; near(i, i + 1, 1); near(i, i + w, 1); near(i, i + w + 1, 1.41); near(i, i + w - 1, 1.41); }
    var ROUND = 6, THICK = 0.05, BULGE = 0.05;
    function rise(i) { var t = 1 - Math.min(deep[i] / ROUND, 1); return BULGE * Math.sqrt(1 - t * t); }
    for (y = 1; y < w - 1; y++) for (x = 1; x < w - 1; x++) {
      i = y * w + x; if (!deep[i]) continue;
      var u = (x - 0.5) / N * 2 - 1, v = (y - 0.5) / N * 2 - 1, z = THICK + rise(i), s = N / 4;
      var n = unit([(rise(i - 1) - rise(i + 1)) * s, (rise(i - w) - rise(i + w)) * s, 1]);
      out.push(u, v, z, n[0], n[1], n[2], 0, u, v, -z, n[0], n[1], -n[2], 0);
      if (deep[i] < 1.5) {
        var e = unit([deep[i - 1] - deep[i + 1], deep[i - w] - deep[i + w], 0.001]);
        for (var k = -THICK; k <= THICK; k += 0.02) out.push(u, v, k, e[0], e[1], 0, 1);
      }
    }
    return new Float32Array(out);
  }

  var depth = new Float32Array(COLS * ROWS), tone = new Float32Array(COLS * ROWS), pen = new Uint8Array(COLS * ROWS);
  function draw() {
    var ca = Math.cos(angle), sa = Math.sin(angle), ct = Math.cos(0.16), st = Math.sin(0.16), i, j;
    // The character never reads backwards: its width flips sign while it is edge on, where that hardly shows.
    var t = Math.max(-1, Math.min(1, ca / 0.3)), flip = t * (1.5 - 0.5 * t * t), side = flip < 0 ? -1 : 1;
    depth.fill(-9);
    for (i = 0; i < points.length; i += 7) {
      var u = points[i] * flip, x = u * ca + points[i + 2] * sa, q = points[i + 2] * ca - u * sa, y = points[i + 1] * ct - q * st, z = points[i + 1] * st + q * ct;
      var k = 4 / (4 - z), at = Math.floor(COLS / 2 + x * k * COLS * 0.45) + COLS * Math.floor(ROWS / 2 + y * k * COLS * 0.27);
      if (z <= depth[at]) continue; // also false outside the grid
      if (!(at >= 0 && at < depth.length)) continue;
      var n = points[i + 3] * side, nx = n * ca + points[i + 5] * sa, p = points[i + 5] * ca - n * sa, ny = points[i + 4] * ct - p * st, nz = points[i + 4] * st + p * ct;
      var lit = Math.max(0, nx * light[0] + ny * light[1] + nz * light[2]), gloss = points[i + 6] ? 0 : Math.pow(Math.max(0, nx * half[0] + ny * half[1] + nz * half[2]), 26);
      depth[at] = z; tone[at] = 0.12 + 0.62 * lit + 0.4 * gloss; pen[at] = points[i + 6] ? 0 : gloss > 0.62 ? 2 : 1;
    }
    var text = ['', '', ''];
    for (j = 0; j < ROWS; j++) {
      for (i = 0; i < COLS; i++) {
        var o = j * COLS + i, ch = depth[o] > -9 ? RAMP[Math.min(RAMP.length - 1, Math.floor(tone[o] * RAMP.length))] : ' ';
        for (var l = 0; l < 3; l++) text[l] += pen[o] === l ? ch : ' ';
      }
      for (l = 0; l < 3; l++) text[l] += '\n';
    }
    pres.forEach(function (e, i) { e.textContent = text[i]; });
  }
  function tick(now) {
    frame = 0;
    if (now - last > 28) { // about 30 a second is plenty for text
      var edge = Math.sin(angle);
      angle += Math.min(0.1, (now - last) / 1000) * 2 * Math.PI / TURN / Math.sqrt(RAMP_UP) * (1 + (RAMP_UP - 1) * edge * edge); last = now; draw();
    }
    wake();
  }
  function wake() { if (!frame && seen && !document.hidden && !still.matches) frame = requestAnimationFrame(tick); }

  fetch(box.dataset.mark).then(function (r) { if (!r.ok) throw r.status; return r.text(); }).then(function (t) {
    points = solid(new DOMParser().parseFromString(t, 'image/svg+xml').querySelector('path').getAttribute('d'));
    pres = pens.map(function (n) { var e = document.createElement('pre'); e.className = n; return e; });
    draw(); box.replaceChildren.apply(box, pres);
    new IntersectionObserver(function (e) { seen = e[0].isIntersecting; wake(); }).observe(box);
    document.addEventListener('visibilitychange', wake);
    still.addEventListener('change', wake);
    wake();
  }).catch(function (e) { console.warn('Plain logo kept:', e); });
})();
