(function () {
  'use strict';

  var LATEST_API = 'https://api.github.com/repos/erickfuzer/Aurora/releases/latest';
  var root = document.documentElement;
  var quiet = matchMedia('(prefers-reduced-motion: reduce)').matches;
  var clamp = function (v, a, b) { return Math.min(b, Math.max(a, v)); };
  var all = function (s) { return Array.prototype.slice.call(document.querySelectorAll(s)); };

  // Tema: um círculo abre a partir do botão, onde o navegador souber fazer isso.
  var toggle = document.querySelector('[data-theme-toggle]');
  toggle.addEventListener('click', function () {
    var next = root.dataset.theme === 'claro' ? 'grafite' : 'claro';
    var apply = function () {
      root.dataset.theme = next;
      try { localStorage.setItem('aurora-tema', next); } catch (e) {}
    };
    if (!document.startViewTransition || quiet) { apply(); return; }
    // Pelo botão, e não pelo clique: quem usa o teclado também começa do lugar certo.
    var box = toggle.getBoundingClientRect();
    root.style.setProperty('--tx', (box.left + box.width / 2) + 'px');
    root.style.setProperty('--ty-pos', (box.top + box.height / 2) + 'px');
    document.startViewTransition(apply);
  });

  // Baixar: o link já aponta para a página da última versão. A consulta troca pelo próprio
  // pacote, e se ela falhar (sem internet, limite do GitHub) o link continua servindo.
  function applyRelease(release) {
    var version = String(release.tag || '').replace(/^v/, '');
    if (!version) return;
    all('[data-version-short]').forEach(function (el) { el.textContent = 'versão ' + version; });
    var size = release.size ? ', ' + Math.round(release.size / 1048576) + ' MB' : '';
    all('[data-version-full]').forEach(function (el) { el.textContent = 'Versão ' + version + ' para Linux de 64 bits' + size; });
    all('[data-release-notes]').forEach(function (el) { if (release.page) el.href = release.page; });
    if (release.url) all('[data-download]').forEach(function (el) { el.href = release.url; el.dataset.direct = '1'; });
  }

  function loadRelease() {
    var cached = null;
    try { cached = JSON.parse(sessionStorage.getItem('aurora-versao')); } catch (e) {}
    if (cached) { applyRelease(cached); return; }
    if (!window.fetch) return;
    fetch(LATEST_API, { headers: { Accept: 'application/vnd.github+json' } })
      .then(function (r) { if (!r.ok) throw new Error(r.status); return r.json(); })
      .then(function (data) {
        var asset = (data.assets || []).filter(function (a) { return a.name === 'aurora-linux-x86_64.tar.gz'; })[0];
        var release = { tag: data.tag_name, page: data.html_url, url: asset && asset.browser_download_url, size: asset && asset.size };
        applyRelease(release);
        try { sessionStorage.setItem('aurora-versao', JSON.stringify(release)); } catch (e) {}
      })
      .catch(function () {});
  }
  loadRelease();

  // Depois de clicar em baixar, mostra o que fazer com o arquivo.
  var toast = document.querySelector('.toast');
  all('[data-download]').forEach(function (el) {
    el.addEventListener('click', function () { if (el.dataset.direct) toast.hidden = false; });
  });
  toast.querySelector('.toast-close').addEventListener('click', function () { toast.hidden = true; });

  all('[data-copy]').forEach(function (button) {
    button.addEventListener('click', function () {
      var text = document.getElementById(button.dataset.copy).textContent;
      var say = function (word) { button.textContent = word; setTimeout(function () { button.textContent = 'Copiar'; }, 2000); };
      if (!navigator.clipboard) { say('Selecione e copie'); return; }
      navigator.clipboard.writeText(text).then(function () { say('Copiado'); }, function () { say('Selecione e copie'); });
    });
  });

  // Estrelas: posições fixas, para não mudar a cada visita.
  all('.sky').forEach(function (sky, n) {
    var seed = 7 + n * 31;
    var rnd = function () { seed = (seed * 16807) % 2147483647; return (seed - 1) / 2147483646; };
    var html = '';
    for (var i = 0; i < 70; i++) {
      var size = rnd() < .12 ? 2.4 : 1 + rnd();
      html += '<i style="left:' + (rnd() * 100).toFixed(2) + '%;top:' + (rnd() * 70).toFixed(2) + '%;width:' + size.toFixed(1) + 'px;height:' + size.toFixed(1)
        + 'px;--d:' + (2.5 + rnd() * 4).toFixed(1) + 's;--o:' + (rnd() * -5).toFixed(1) + 's;--b:' + (.35 + rnd() * .55).toFixed(2) + '"></i>';
    }
    sky.insertAdjacentHTML('beforeend', html);
  });

  // A aurora, desenhada pela placa de vídeo como a da IDE. Sem WebGL, fica o degradê do CSS.
  var SHADER = [
    'precision highp float; uniform vec2 size; uniform float time; uniform float base;',
    'float hash(float n) { return fract(sin(n * 127.1) * 43758.5453); }',
    'float noise(float x) { float i = floor(x), f = fract(x); return mix(hash(i), hash(i + 1.), f * f * (3. - 2. * f)); }',
    'vec3 curtain(vec2 p, float at, float tall, float seed, float gain) {',
    '  float drift = time * .035;',
    '  float edge = at + .13 * (noise(p.x * 1.3 + seed + drift) - .5) + .05 * (noise(p.x * 3.7 - drift * 1.6 + seed * 2.) - .5);',
    '  float up = p.y - edge;',
    '  float rays = .34 + .5 * noise(p.x * 9. + seed * 3. + drift * 2.) + .36 * noise(p.x * 34. + seed * 5. - drift * 3.) + .16 * noise(p.x * 95. + seed - drift * 4.);',
    '  rays *= .45 + .9 * noise(p.x * 1.1 + seed * 7. - drift);',
    '  float light = up > 0. ? exp(-up / (tall * (.25 + .3 * noise(p.x * 5. + seed + drift)))) : exp(up / .014);',
    '  float h = clamp(up / tall, 0., 1.);',
    '  vec3 tint = mix(vec3(.62, 1., .84), vec3(.2, .8, .56), smoothstep(0., .1, h));',
    '  tint = mix(tint, vec3(.13, .5, .5), smoothstep(.1, .5, h)); tint = mix(tint, vec3(.36, .2, .62), smoothstep(.42, 1., h));',
    '  return tint * light * rays * gain;',
    '}',
    'void main() {',
    '  vec2 uv = gl_FragCoord.xy / size; vec2 p = vec2(uv.x * max(size.x / size.y, .8) * .9, uv.y);',
    '  vec3 c = curtain(p, base, .72, 3.1, .66) + curtain(p * vec2(.8, 1.), base + .1, .55, 11.7, .2);',
    '  c *= smoothstep(1.02, .7, uv.y); c += (hash(gl_FragCoord.x + gl_FragCoord.y * 57.) - .5) / 255.;',
    '  gl_FragColor = vec4(c, max(c.r, max(c.g, c.b)));',
    '}'].join('\n');
  all('[data-aurora]').forEach(function (canvas) {
    var gl = canvas.getContext('webgl', { alpha: true, antialias: false, powerPreference: 'low-power' });
    if (!gl) return;
    var program = gl.createProgram();
    [[gl.VERTEX_SHADER, 'attribute vec2 at; void main() { gl_Position = vec4(at, 0., 1.); }'], [gl.FRAGMENT_SHADER, SHADER]].forEach(function (part) {
      var shader = gl.createShader(part[0]);
      gl.shaderSource(shader, part[1]); gl.compileShader(shader); gl.attachShader(program, shader);
    });
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return;
    gl.useProgram(program);
    gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    var at = gl.getAttribLocation(program, 'at');
    gl.enableVertexAttribArray(at); gl.vertexAttribPointer(at, 2, gl.FLOAT, false, 0, 0);
    var place = function (name) { return gl.getUniformLocation(program, name); };
    var size = place('size'), time = place('time'), base = place('base');
    var visible = false, last = 0, asked = 0;
    function draw(now) {
      // Metade dos pontos basta: a luz já é difusa.
      var w = Math.max(1, Math.round(canvas.clientWidth * .6)), h = Math.max(1, Math.round(canvas.clientHeight * .6));
      if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; gl.viewport(0, 0, w, h); }
      gl.uniform2f(size, w, h); gl.uniform1f(time, 40 + now / 1000); gl.uniform1f(base, canvas.parentNode.classList.contains('low') ? .05 : .2);
      gl.drawArrays(gl.TRIANGLES, 0, 3);
    }
    function loop(now) {
      asked = 0;
      if (!visible || quiet) return;
      if (now - last > 32) { last = now; draw(now); }
      asked = requestAnimationFrame(loop);
    }
    draw(0);
    canvas.parentNode.classList.add('ready');
    addEventListener('resize', function () { if (!visible || quiet) draw(0); });
    if (!('IntersectionObserver' in window)) return;
    new IntersectionObserver(function (entries) {
      visible = entries[0].isIntersecting;
      if (visible && !asked) asked = requestAnimationFrame(loop);
    }).observe(canvas);
  });

  // Revelar ao chegar perto
  var reveals = all('.reveal');
  if ('IntersectionObserver' in window) {
    var seen = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (entry.isIntersecting) { entry.target.classList.add('in'); seen.unobserve(entry.target); }
      });
    }, { rootMargin: '0px 0px -8% 0px', threshold: .06 });
    reveals.forEach(function (el) { seen.observe(el); });
  } else {
    reveals.forEach(function (el) { el.classList.add('in'); });
  }

  // Tudo o que anda com a rolagem
  var heroShot = document.querySelector('.hero-shot');
  var story = document.querySelector('.story');
  var win = document.querySelector('.win');
  var steps = all('.story-copy article');
  var linePosition = document.querySelector('.bar-pos');
  var capsule = document.querySelector('.capsule');
  var pageThread = document.querySelector('.page-thread');
  var download = document.getElementById('baixar');
  var ticking = false;
  var currentStep = -1;

  function setStep(step) {
    if (step === currentStep) return;
    currentStep = step;
    win.dataset.stage = step;
    steps.forEach(function (el, i) { el.classList.toggle('on', i === step); });
  }

  function frame() {
    ticking = false;
    var vh = innerHeight;

    var heroTop = heroShot.getBoundingClientRect().top;
    heroShot.style.setProperty('--h', clamp((vh * .92 - heroTop) / (vh * .75), 0, 1).toFixed(3));

    var box = story.getBoundingClientRect();
    var p = clamp(-box.top / Math.max(1, box.height - vh), 0, 1);
    // A primeira parte é o fio descendo, linha por linha, até a linha 8.
    var line = p < .36 ? 1 + Math.round(p / .36 * 7) : 8;
    win.style.setProperty('--line', line);
    linePosition.textContent = 'Ln ' + line + ', Col ' + (line === 8 ? 5 : 1);
    setStep(p < .36 ? 0 : p < .68 ? 1 : 2);

    var inStory = box.top < vh * .55 && box.bottom > vh * .45;
    var low = download.getBoundingClientRect().top < vh * .72;
    capsule.classList.toggle('show', !inStory && !low);

    var total = document.documentElement.scrollHeight - vh;
    pageThread.style.setProperty('--fio', (scrollY / Math.max(1, total) * vh).toFixed(1) + 'px');
    pageThread.classList.toggle('on', scrollY > vh * .4 && !inStory);
  }

  function schedule() {
    if (!ticking) { ticking = true; requestAnimationFrame(frame); }
  }
  addEventListener('scroll', schedule, { passive: true });
  addEventListener('resize', schedule);
  frame();

  // O Emmet de verdade faz exatamente isto, e o resultado é o mesmo dos testes da IDE.
  (function () {
    var card = document.querySelector('[data-emmet]');
    if (!card) return;
    var box = card.querySelector('.emmet');
    var typed = box.querySelector('.emmet-typed span');
    var text = 'div.cartao>h2+p';
    if (quiet) { box.classList.add('out'); return; }
    var wait = function (ms) { return new Promise(function (ok) { setTimeout(ok, ms); }); };
    var running = false;
    var visible = false;

    async function loop() {
      running = true;
      while (visible) {
        box.classList.remove('out', 'key', 'press');
        typed.textContent = '';
        await wait(500);
        for (var i = 1; i <= text.length && visible; i++) {
          typed.textContent = text.slice(0, i);
          await wait(70 + (i % 3) * 22);
        }
        box.classList.add('key');
        await wait(620);
        box.classList.add('press');
        await wait(130);
        box.classList.remove('press');
        box.classList.add('out');
        await wait(420);
        box.classList.remove('key');
        await wait(3200);
      }
      running = false;
    }

    if (!('IntersectionObserver' in window)) { box.classList.add('out'); return; }
    new IntersectionObserver(function (entries) {
      visible = entries[0].isIntersecting;
      if (visible && !running) loop();
    }, { threshold: .4 }).observe(box);
  })();

  // Comparar os temas: uma varrida leve na primeira vez ensina que dá para arrastar.
  (function () {
    var compare = document.querySelector('.compare');
    if (!compare) return;
    var input = compare.querySelector('input');
    var set = function (v) { compare.style.setProperty('--x', v + '%'); };
    var touched = false;
    input.addEventListener('input', function () { touched = true; set(input.value); });
    if (quiet || !('IntersectionObserver' in window)) return;
    var hint = new IntersectionObserver(function (entries) {
      if (!entries[0].isIntersecting) return;
      hint.disconnect();
      var start = performance.now();
      (function step(now) {
        if (touched) return;
        var t = (now - start) / 2600;
        if (t >= 1) { set(50); input.value = 50; return; }
        var v = 50 + Math.sin(t * Math.PI * 2) * 24 * (1 - t);
        set(v.toFixed(2));
        input.value = v;
        requestAnimationFrame(step);
      })(start);
    }, { threshold: .5 });
    hint.observe(compare);
  })();
})();
